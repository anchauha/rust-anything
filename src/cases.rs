//! `cases`: what a recording holds, per function. Count, how many threw, the kinds of value each
//! parameter took and the kinds of result, so nobody has to script over `cases.jsonl` to see
//! what the generator drew or which markers (`$utf16`, `$bigint`, `$date`) the recording uses.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;

use crate::harness::{CASES, parse_deep};

/// How often each kind of value was recorded: `string`, `number`, `bool`, `null`, `array`,
/// `array<string|number>`, `object`, or a marker such as `$utf16`.
pub type Kinds = BTreeMap<String, usize>;

#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct FunctionStats {
    /// A function, a class (its constructor arguments are the parameters) or a method, `Class.method`.
    pub name: String,
    pub cases: usize,
    /// Calls that ended in an error or a panic. For a class entry that is a constructor that
    /// threw; a method that threw counts under `Class.method`.
    pub threw: usize,
    /// One map per parameter position, in order.
    pub params: Vec<Kinds>,
    /// Keyword arguments by name (Python and Ruby; Python keyword-only parameters are recorded here).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub kwargs: BTreeMap<String, Kinds>,
    pub results: Kinds,
    /// Recorded lines by where they came from: `generated`, `inputs`, `tests`, `fuzz`, a
    /// journal's source, or `unknown` for a recording made before sources were kept. Method
    /// entries of a class have none: their calls are lines of the class.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, usize>,
}

#[derive(Debug, Serialize)]
pub struct Stats {
    pub file: String,
    /// Recorded lines (a class scenario is one, however many calls it makes).
    pub cases: usize,
    /// The last line did not parse, as when a recording is in progress, and was skipped.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub torn: bool,
    pub functions: Vec<FunctionStats>,
}

/// The markers the encoders write (`$object` is not one: it wraps a plain object that looks like
/// a marker). Shortcut: a list kept by hand, so a marker added to an encoder reads as `object`
/// here until it is added.
const MARKERS: [&str; 35] = [
    "$undefined",
    "$utf16",
    "$num",
    "$bigint",
    "$date",
    "$bytes",
    "$buffer",
    "$map",
    "$set",
    "$typed",
    "$function",
    "$symbol",
    "$regexp",
    "$error",
    "$resource",
    "$tuple",
    "$int",
    "$dict",
    "$path",
    "$codepoints",
    "$cycle",
    "$sym",
    "$hash",
    "$repr",
    "$sha256",
    "$float",
    "$uuid",
    "$timedelta",
    "$time",
    "$range",
    "$numpy",
    "$fraction",
    "$decimal",
    "$datetime",
    "$complex",
];

/// The kind of one recorded value: a marker is an object with one key from [`MARKERS`].
fn kind(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(_) => "bool".into(),
        Value::Number(_) => "number".into(),
        Value::String(_) => "string".into(),
        Value::Object(o) => match o.keys().next() {
            Some(k) if o.len() == 1 && MARKERS.contains(&k.as_str()) => k.clone(),
            _ => "object".into(),
        },
        Value::Array(items) => {
            let mut inner: Vec<String> = items
                .iter()
                .map(|i| match i {
                    Value::Array(_) => "array".to_string(),
                    other => kind(other),
                })
                .collect();
            inner.sort();
            inner.dedup();
            if inner.is_empty() {
                "array".into()
            } else {
                format!("array<{}>", inner.join("|"))
            }
        }
    }
}

/// Counts one call: its arguments by position and by keyword, whether it threw, and the kind of
/// what it returned.
fn count(s: &mut FunctionStats, args: Option<&Vec<Value>>, kwargs: &Value, outcome: &Value) {
    s.cases += 1;
    for (n, arg) in args.into_iter().flatten().enumerate() {
        if s.params.len() <= n {
            s.params.resize_with(n + 1, Kinds::new);
        }
        *s.params[n].entry(kind(arg)).or_default() += 1;
    }
    for (name, v) in kwargs.as_object().into_iter().flatten() {
        *s.kwargs
            .entry(name.clone())
            .or_default()
            .entry(kind(v))
            .or_default() += 1;
    }
    if outcome.get("error").is_some() || outcome.get("panic").is_some() {
        s.threw += 1;
    }
    if let Some(ok) = outcome.get("ok") {
        *s.results.entry(kind(ok)).or_default() += 1;
    }
}

/// Statistics over the lines of a `cases.jsonl`, by function. A class is one entry for its
/// constructor (`results[0]`), and each method is its own entry, `Class.method`, from `calls`
/// and the steps after the constructor. A last line that does not parse is a recording in
/// progress and is skipped.
pub fn stats(text: &str) -> Result<Vec<FunctionStats>> {
    Ok(scan(text.as_bytes())?.0)
}

/// [`stats`], the number of recorded lines, and whether a torn last line was skipped. It reads
/// bytes: a write cut inside a multibyte character leaves a last line that is not UTF-8 either.
fn scan(bytes: &[u8]) -> Result<(Vec<FunctionStats>, usize, bool)> {
    let (mut recorded, mut torn) = (0, false);
    let mut by_name: BTreeMap<String, FunctionStats> = BTreeMap::new();
    let lines: Vec<(usize, &[u8])> = bytes
        .split(|&b| b == b'\n')
        .enumerate()
        .filter(|(_, l)| !l.trim_ascii().is_empty())
        .collect();
    for (at, &(i, line)) in lines.iter().enumerate() {
        let parsed = std::str::from_utf8(line)
            .map_err(anyhow::Error::from)
            .and_then(|l| parse_deep(l).map_err(anyhow::Error::from));
        let case = match parsed {
            Ok(case) => case,
            Err(_) if at + 1 == lines.len() => {
                torn = true;
                break;
            }
            Err(e) => return Err(e).with_context(|| format!("{CASES} line {}", i + 1)),
        };
        recorded += 1;
        if let Some(name) = case["fn"].as_str() {
            let s = by_name.entry(name.to_string()).or_default();
            s.name = name.to_string();
            count(s, case["args"].as_array(), &case["kwargs"], &case);
        } else if let Some(class) = case["class"].as_str() {
            let steps = case["results"].as_array();
            let step = |n: usize| steps.and_then(|r| r.get(n)).unwrap_or(&Value::Null);
            let s = by_name.entry(class.to_string()).or_default();
            s.name = class.to_string();
            let ctor = step(0);
            count(s, case["ctor"].as_array(), &Value::Null, ctor);
            // The constructor's `{ok: true}` is no result worth a kind.
            s.results.clear();
            for (n, call) in case["calls"].as_array().into_iter().flatten().enumerate() {
                let (Some(method), Some(outcome)) =
                    (call["method"].as_str(), steps.and_then(|r| r.get(n + 1)))
                else {
                    continue;
                };
                let name = format!("{class}.{method}");
                let m = by_name.entry(name.clone()).or_default();
                m.name = name;
                count(m, call["args"].as_array(), &call["kwargs"], outcome);
            }
        }
    }
    Ok((by_name.into_values().collect(), recorded, torn))
}

pub fn read(crate_dir: &Path) -> Result<Stats> {
    if !crate_dir.is_dir() {
        bail!(
            "no folder {} (run `rust-anything bridge` first)",
            crate_dir.display()
        );
    }
    let path = crate_dir.join(CASES);
    if !path.exists() {
        bail!(
            "no {CASES} in {} (run `rust-anything record` first)",
            crate_dir.display()
        );
    }
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let (mut functions, cases, torn) = scan(&bytes)?;
    count_sources(
        &bytes,
        &mut functions,
        crate::recording::sources_kept(crate_dir),
    );
    Ok(Stats {
        file: path.display().to_string(),
        cases,
        torn,
        functions,
    })
}

fn kinds_text(k: &Kinds) -> String {
    let mut sorted: Vec<_> = k.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    sorted
        .iter()
        .map(|(kind, n)| format!("{kind} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn text(s: &Stats) -> String {
    let mut out = format!(
        "{}: {} {}\n",
        s.file,
        s.cases,
        if s.cases == 1 { "case" } else { "cases" }
    );
    if s.torn {
        out.push_str("skipped a torn last line\n");
    }
    for f in &s.functions {
        let share = f.threw * 100 / f.cases.max(1);
        let _ = writeln!(
            out,
            "\n{}: {} {}, {} threw ({share}%)",
            f.name,
            f.cases,
            if f.cases == 1 { "case" } else { "cases" },
            f.threw
        );
        for (n, p) in f.params.iter().enumerate() {
            let _ = writeln!(out, "  arg {n}: {}", kinds_text(p));
        }
        for (name, k) in &f.kwargs {
            let _ = writeln!(out, "  kwarg {name}: {}", kinds_text(k));
        }
        if !f.results.is_empty() {
            let _ = writeln!(out, "  result: {}", kinds_text(&f.results));
        }
        if !f.sources.is_empty() {
            let _ = writeln!(out, "  from: {}", kinds_text(&f.sources));
        }
    }
    out
}

/// Adds to each function how many of its lines came from each source.
fn count_sources(bytes: &[u8], functions: &mut [FunctionStats], kept: bool) {
    for line in bytes.split(|&b| b == b'\n') {
        let Some(case) = std::str::from_utf8(line)
            .ok()
            .filter(|l| !l.trim().is_empty())
            .and_then(|l| parse_deep(l).ok())
        else {
            continue;
        };
        let Some(name) = case["fn"].as_str().or_else(|| case["class"].as_str()) else {
            continue;
        };
        if let Some(f) = functions.iter_mut().find(|f| f.name == name) {
            let source = crate::recording::source_kind(case.get(crate::recording::FROM), kept);
            *f.sources.entry(source).or_default() += 1;
        }
    }
}

/// What `cases --minimize` found: the lines it drops and why. Nothing is written unless asked.
#[derive(Debug, Serialize)]
pub struct Minimized {
    pub schema: String,
    pub file: String,
    /// Recorded lines before.
    pub cases: usize,
    /// Lines that stay.
    pub kept: usize,
    pub dropped: Vec<Dropped>,
    /// Whether `cases.jsonl` was rewritten (`--write`).
    pub written: bool,
    /// Whether the recording says where each case came from. Without that (a recording made
    /// before sources were kept) only exact duplicates are dropped.
    pub sources_known: bool,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Dropped {
    /// Line in `cases.jsonl`, from 1.
    pub line: usize,
    #[serde(rename = "fn")]
    pub function: String,
    /// `exact duplicate`, or `same shape and outcome` for a generated case.
    pub reason: String,
    /// The line that stays and covers it.
    pub same_as: usize,
    pub source: String,
}

/// The shape of a value, finer than its [`kind`]: the sign of a number, whether it is whole and
/// whether it fits 32 bits or 53, whether a string is empty, ASCII or not and its rough length,
/// the shapes inside a list and their order, and the keys of an object. Two generated arguments
/// of one shape that give the same outcome test the same thing.
fn shape(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            let x = n.as_f64().unwrap_or_default();
            let sign = if x < 0.0 {
                "-"
            } else if x > 0.0 {
                "+"
            } else {
                "0"
            };
            let whole = if n.is_f64() && x.fract() != 0.0 {
                "frac"
            } else if n.is_f64() {
                "float"
            } else {
                "int"
            };
            let size = match x.abs() {
                a if a < 2f64.powi(31) => "",
                a if a < 2f64.powi(53) => "big",
                _ => "huge",
            };
            format!("{whole}{sign}{size}")
        }
        Value::String(text) => {
            let len = match text.chars().count() {
                0 => return "\"\"".into(),
                1 => "1",
                2..=8 => "short",
                9..=64 => "medium",
                _ => "long",
            };
            let chars = if !text.is_ascii() {
                "unicode"
            } else if text.trim().is_empty() {
                "space"
            } else if text.trim() != text {
                "padded"
            } else {
                "ascii"
            };
            format!("str:{chars}:{len}")
        }
        Value::Array(items) if items.len() <= 4 => {
            let inner: Vec<String> = items.iter().map(shape).collect();
            format!("[{}]{}", inner.join(","), order(items))
        }
        Value::Array(items) => {
            let mut inner: Vec<String> = items.iter().map(shape).collect();
            inner.sort();
            inner.dedup();
            format!("[{}…]{}", inner.join("|"), order(items))
        }
        Value::Object(o) => match o.iter().next() {
            Some((k, inner)) if o.len() == 1 && k.starts_with('$') => match inner {
                Value::String(s) if s.len() <= 16 => format!("{k}:{s}"),
                _ => format!("{k}:{}", shape(inner)),
            },
            _ => {
                let keys: Vec<String> =
                    o.iter().map(|(k, x)| format!("{k}:{}", shape(x))).collect();
                format!("{{{}}}", keys.join(","))
            }
        },
    }
}

/// `<` for a list of numbers or strings in ascending order, `>` for descending, `~` for neither:
/// a sort or a search tells those apart.
fn order(items: &[Value]) -> &'static str {
    if items.len() < 2 {
        return "";
    }
    let numbers: Option<Vec<f64>> = items.iter().map(Value::as_f64).collect();
    let texts: Option<Vec<&str>> = items.iter().map(Value::as_str).collect();
    let (up, down) = match (numbers, texts) {
        (Some(n), _) => (
            n.windows(2).all(|w| w[0] <= w[1]),
            n.windows(2).all(|w| w[0] >= w[1]),
        ),
        (_, Some(t)) => (
            t.windows(2).all(|w| w[0] <= w[1]),
            t.windows(2).all(|w| w[0] >= w[1]),
        ),
        _ => return "",
    };
    match (up, down) {
        (true, _) => "<",
        (_, true) => ">",
        _ => "~",
    }
}

/// A line without its source, numbers and key order made canonical: two lines with the same
/// identity record the same call with the same outcome.
fn identity(case: &Value) -> String {
    let mut c = case.clone();
    if let Some(map) = c.as_object_mut() {
        map.remove(crate::recording::FROM);
        map.remove("module");
    }
    crate::fuzz::norm(&c).to_string()
}

/// The function, the shapes of its arguments and what it did: everything but the values of the
/// arguments. `None` for a class scenario, which is a sequence and never merged.
fn signature(case: &Value) -> Option<String> {
    let name = case["fn"].as_str()?;
    let mut outcome = case.clone();
    if let Some(map) = outcome.as_object_mut() {
        for key in ["fn", "args", "kwargs", "module", crate::recording::FROM] {
            map.remove(key);
        }
    }
    let kwargs: Vec<String> = case["kwargs"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{k}={}", shape(v)))
        .collect();
    let args: Vec<String> = case["args"]
        .as_array()
        .into_iter()
        .flatten()
        .map(shape)
        .collect();
    Some(format!(
        "{name}\0{}\0{}\0{}",
        args.join(","),
        kwargs.join(","),
        crate::fuzz::norm(&outcome)
    ))
}

/// The lines of a recording to drop: exact duplicates of an earlier line (any source), and
/// generated cases whose argument shapes and outcome a kept line already has. Cases from tests,
/// inputs files, fuzz finds and journals stay, and so does any case a `known-diffs.jsonl` entry
/// names. Returns the dropped lines and the number of recorded lines.
fn plan(text: &str, kept: bool, known: &[Value]) -> Result<(Vec<Dropped>, usize)> {
    let named: std::collections::HashSet<String> = known
        .iter()
        .filter(|e| e.get("args").is_some())
        .map(|e| crate::fuzz::key(&e["fn"], &e["args"]))
        .collect();
    let mut lines = Vec::new();
    let all: Vec<&str> = text.lines().collect();
    for (i, line) in all.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let case = match parse_deep(line) {
            Ok(case) => case,
            Err(_) if i + 1 == all.len() => {
                bail!(
                    "the last line of {CASES} does not parse: a recording may be running; try again when it is done"
                )
            }
            Err(e) => return Err(e).with_context(|| format!("{CASES} line {}", i + 1)),
        };
        lines.push((i + 1, case));
    }
    let source =
        |case: &Value| crate::recording::source_kind(case.get(crate::recording::FROM), kept);
    let mut exact: BTreeMap<String, usize> = BTreeMap::new();
    let mut shapes: BTreeMap<String, usize> = BTreeMap::new();
    let mut dropped = Vec::new();
    let name = |case: &Value| {
        case["fn"]
            .as_str()
            .or_else(|| case["class"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    let mut stays = vec![true; lines.len()];
    for (n, (_, case)) in lines.iter().enumerate() {
        let id = identity(case);
        let Some(&first) = exact.get(&id) else {
            exact.insert(id, n);
            continue;
        };
        let (gone, stay) = if source(&lines[first].1) == "generated" && source(case) != "generated"
        {
            exact.insert(id, n);
            (first, n)
        } else {
            (n, first)
        };
        stays[gone] = false;
        dropped.push(Dropped {
            line: lines[gone].0,
            function: name(case),
            reason: "exact duplicate".into(),
            same_as: lines[stay].0,
            source: source(&lines[gone].1),
        });
    }
    let generated = |case: &Value| source(case) == "generated";
    let protected = |case: &Value| {
        crate::fuzz::case_keys(case)
            .iter()
            .any(|k| named.contains(k))
    };
    for (n, (line, case)) in lines.iter().enumerate() {
        if stays[n]
            && !generated(case)
            && let Some(sig) = signature(case)
        {
            shapes.entry(sig).or_insert(*line);
        }
    }
    for (n, (line, case)) in lines.iter().enumerate() {
        if !stays[n] || !generated(case) {
            continue;
        }
        let Some(sig) = signature(case) else {
            continue;
        };
        match shapes.get(&sig) {
            Some(&first) if !protected(case) => dropped.push(Dropped {
                line: *line,
                function: name(case),
                reason: "same shape and outcome".into(),
                same_as: first,
                source: source(case),
            }),
            Some(_) => {}
            None => {
                shapes.insert(sig, *line);
            }
        }
    }
    dropped.sort_by_key(|d| d.line);
    Ok((dropped, lines.len()))
}

/// `cases --minimize`: what dropping the cases that add nothing new would remove from the
/// recording, and with `write`, the recording without them. The kept lines stay byte for byte,
/// and `recorded-from.json` gets the new hash, so `diff` and `gate` still trust the recording.
pub fn minimize(crate_dir: &Path, write: bool) -> Result<Minimized> {
    let path = crate_dir.join(CASES);
    if !path.exists() {
        bail!(
            "no {CASES} in {} (run `rust-anything record` first)",
            crate_dir.display()
        );
    }
    let _lock = if write {
        Some(crate::fuzz::RecordingLock::take_recovered(
            &std::path::absolute(crate_dir)?,
        )?)
    } else {
        None
    };
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let kept = crate::recording::sources_kept(crate_dir);
    let known = crate::recording::known_diffs(crate_dir).unwrap_or_default();
    let (dropped, cases) = plan(&text, kept, &known)?;
    let written = write && !dropped.is_empty();
    if written {
        let gone: std::collections::HashSet<usize> = dropped.iter().map(|d| d.line).collect();
        let mut out = String::with_capacity(text.len());
        for (i, line) in text.lines().enumerate() {
            if !line.trim().is_empty() && !gone.contains(&(i + 1)) {
                out.push_str(line);
                out.push('\n');
            }
        }
        let tmp = crate_dir.join(format!(".{CASES}.minimize.{}.tmp", std::process::id()));
        std::fs::write(&tmp, out).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("writing {}", path.display()))?;
        crate::recording::rehash_cases(
            crate_dir,
            serde_json::json!({ "dropped": dropped.len(), "from": cases }),
        )?;
    }
    Ok(Minimized {
        schema: crate::state::schema("minimize"),
        file: path.display().to_string(),
        cases,
        kept: cases - dropped.len(),
        dropped,
        written,
        sources_known: kept,
    })
}

/// The report of `cases --minimize`, largest functions first, with the line each dropped one
/// duplicates.
pub fn minimize_text(m: &Minimized) -> String {
    let mut out = format!(
        "{}: {} of {} {} add nothing new\n",
        m.file,
        m.dropped.len(),
        m.cases,
        if m.cases == 1 { "case" } else { "cases" }
    );
    if !m.sources_known {
        out.push_str(
            "This recording does not say where its cases came from (recorded before sources were \
             kept): only exact duplicates are dropped. Record again to drop generated cases that \
             repeat a shape and outcome.\n",
        );
    }
    let mut by_fn: BTreeMap<&str, Vec<&Dropped>> = BTreeMap::new();
    for d in &m.dropped {
        by_fn.entry(&d.function).or_default().push(d);
    }
    let mut groups: Vec<_> = by_fn.into_iter().collect();
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
    for (function, list) in groups {
        let _ = writeln!(out, "\n{function}: {} dropped", list.len());
        for d in list.iter().take(20) {
            let _ = writeln!(
                out,
                "  line {}: {}, {} (same as line {})",
                d.line, d.source, d.reason, d.same_as
            );
        }
        if list.len() > 20 {
            let _ = writeln!(out, "  ... and {} more", list.len() - 20);
        }
    }
    if m.written {
        let _ = writeln!(
            out,
            "\nWrote {CASES}: {} cases left. If the original keeps state between calls, record \
             again instead: the cases left were recorded after the dropped ones ran.",
            m.kept
        );
    } else if !m.dropped.is_empty() {
        out.push_str("\nNothing written: run again with --write to drop them.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // The shape `runScenario` records: `results[0]` is the constructor, then one step per call.
    const LINES: &str = concat!(
        r#"{"fn":"f","args":["a",1,[1,"x"]],"ok":-1}"#,
        "\n",
        r#"{"fn":"f","args":[{"$utf16":[55357]},null,[]],"error":"boom"}"#,
        "\n",
        r#"{"fn":"f","args":["b",{"$bigint":"1"},{"k":1}],"ok":{"$date":"x"}}"#,
        "\n",
        r#"{"class":"C","ctor":[true],"calls":[{"method":"inc","args":[2]},{"method":"inc","args":["x"]}],"results":[{"ok":true},{"ok":3},{"error":"e"}]}"#,
        "\n",
    );

    fn find<'a>(all: &'a [FunctionStats], name: &str) -> &'a FunctionStats {
        all.iter().find(|f| f.name == name).unwrap()
    }

    #[test]
    fn counts_throws_and_kinds_per_parameter() {
        let all = stats(LINES).unwrap();
        let f = find(&all, "f");
        assert_eq!((f.cases, f.threw), (3, 1));
        assert_eq!(
            f.params[0],
            Kinds::from([("string".into(), 2), ("$utf16".into(), 1)])
        );
        assert_eq!(f.params[1].get("$bigint"), Some(&1));
        assert_eq!(
            f.params[2],
            Kinds::from([
                ("array<number|string>".into(), 1),
                ("array".into(), 1),
                ("object".into(), 1)
            ])
        );
        assert_eq!(
            f.results,
            Kinds::from([("number".into(), 1), ("$date".into(), 1)])
        );
    }

    #[test]
    fn a_class_gets_its_constructor_and_one_entry_per_method() {
        let all = stats(LINES).unwrap();
        let c = find(&all, "C");
        assert_eq!((c.cases, c.threw), (1, 0));
        assert_eq!(c.params[0].get("bool"), Some(&1));
        assert!(c.results.is_empty(), "the constructor's ok is no result");
        let inc = find(&all, "C.inc");
        assert_eq!((inc.cases, inc.threw), (2, 1));
        assert_eq!(
            inc.params[0],
            Kinds::from([("number".into(), 1), ("string".into(), 1)])
        );
        assert_eq!(inc.results, Kinds::from([("number".into(), 1)]));
    }

    #[test]
    fn only_real_markers_are_markers() {
        assert_eq!(
            kind(&serde_json::json!({"$object": {"$utf16": 1}})),
            "object"
        );
        assert_eq!(kind(&serde_json::json!({"$ref": "#/a"})), "object");
        for m in ["$function", "$symbol", "$regexp", "$error", "$resource"] {
            assert_eq!(kind(&serde_json::json!({ m: "x" })), m);
        }
        assert_eq!(kind(&serde_json::json!({"$utf16": [1]})), "$utf16");
    }

    #[test]
    fn a_torn_last_line_is_skipped_but_an_earlier_one_is_an_error() {
        let torn = "{\"fn\":\"f\",\"args\":[],\"ok\":1}\n{\"fn\":\"f\",\"ar";
        assert_eq!(stats(torn).unwrap()[0].cases, 1);
        assert!(stats("{\"fn\":\"f\",\"ar\n{\"fn\":\"f\"}\n").is_err());
    }

    #[test]
    fn keyword_arguments_are_counted_by_name() {
        let all = stats(concat!(
            r#"{"fn":"scale","args":[3],"kwargs":{"by":10},"ok":30}"#,
            "\n",
            r#"{"fn":"scale","args":[4],"kwargs":{"by":"x"},"error":"e"}"#,
            "\n",
            r#"{"fn":"plain","args":[1],"ok":1}"#,
            "\n",
        ))
        .unwrap();
        let f = find(&all, "scale");
        assert_eq!(f.params[0].get("number"), Some(&2));
        assert_eq!(
            f.kwargs["by"],
            Kinds::from([("number".into(), 1), ("string".into(), 1)])
        );
        assert!(find(&all, "plain").kwargs.is_empty());
        let s = Stats {
            file: "c".into(),
            cases: 3,
            torn: false,
            functions: all,
        };
        assert!(
            text(&s).contains("  kwarg by: number 1, string 1\n"),
            "{}",
            text(&s)
        );
    }

    #[test]
    fn a_tail_torn_inside_a_multibyte_character_is_skipped() {
        let mut bytes =
            b"{\"fn\":\"f\",\"args\":[\"a\"],\"ok\":1}\n{\"fn\":\"f\",\"args\":[\"".to_vec();
        bytes.extend_from_slice(&"é".as_bytes()[..1]);
        let (all, lines, torn) = scan(&bytes).unwrap();
        assert_eq!((lines, torn, all[0].cases), (1, true, 1));
        // `read` gets there too, instead of failing on the whole file.
        let dir = std::env::temp_dir().join(format!("ra-cases-torn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CASES), &bytes).unwrap();
        let read_back = read(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let s = read_back.unwrap();
        assert_eq!((s.cases, s.torn), (1, true));
        // The same bytes anywhere but the last line are an error that names the line.
        bytes.extend_from_slice(b"\n{\"fn\":\"f\",\"args\":[],\"ok\":1}\n");
        let err = format!("{:#}", scan(&bytes).unwrap_err());
        assert!(err.contains("line 2"), "{err}");
    }

    #[test]
    fn the_header_counts_recorded_lines_not_method_calls() {
        let (all, lines, torn) = scan(LINES.as_bytes()).unwrap();
        assert_eq!((lines, torn), (4, false));
        assert!(all.iter().map(|f| f.cases).sum::<usize>() > lines);
        let (_, lines, torn) = scan(format!("{LINES}{{\"fn\"").as_bytes()).unwrap();
        assert_eq!((lines, torn), (4, true));
        let s = Stats {
            file: "c".into(),
            cases: lines,
            torn,
            functions: all,
        };
        assert!(text(&s).starts_with("c: 4 cases\nskipped a torn last line\n"));
    }

    #[test]
    fn text_shows_the_share_that_threw() {
        let s = Stats {
            file: "cases.jsonl".into(),
            cases: 3,
            torn: false,
            functions: stats(LINES).unwrap(),
        };
        assert!(
            text(&s).contains("f: 3 cases, 1 threw (33%)"),
            "{}",
            text(&s)
        );
        assert!(text(&s).contains("C: 1 case, 0 threw (0%)"), "{}", text(&s));
    }

    fn dropped_lines(text: &str, kept: bool, known: &[Value]) -> Vec<(usize, &'static str, usize)> {
        plan(text, kept, known)
            .unwrap()
            .0
            .into_iter()
            .map(|d| {
                let reason = if d.reason == "exact duplicate" {
                    "exact"
                } else {
                    "shape"
                };
                (d.line, reason, d.same_as)
            })
            .collect()
    }

    const RECORDING: &str = concat!(
        r#"{"fn":"f","args":[0,2],"ok":0}"#,
        "\n",
        r#"{"fn":"f","args":[0,5],"ok":0}"#,
        "\n",
        r#"{"fn":"f","args":[2,0],"ok":0}"#,
        "\n",
        r#"{"fn":"f","args":[0,9],"ok":0,"from":{"source":"tests","line":3}}"#,
        "\n",
        r#"{"fn":"f","args":[0,9],"ok":0,"from":{"source":"inputs","line":1}}"#,
        "\n",
        r#"{"fn":"f","args":[0,4],"ok":0,"from":{"source":"tests","line":8}}"#,
        "\n",
        r#"{"fn":"f","args":[0,3000000000],"ok":0}"#,
        "\n",
        r#"{"fn":"f","args":[0,7],"error":"boom"}"#,
        "\n",
        r#"{"fn":"f","args":[0,2],"ok":0}"#,
        "\n",
    );

    #[test]
    fn minimizing_drops_generated_repeats_and_exact_duplicates_only() {
        assert_eq!(
            dropped_lines(RECORDING, true, &[]),
            vec![
                (1, "shape", 4),
                (2, "shape", 4),
                (5, "exact", 4),
                (9, "exact", 1)
            ]
        );
    }

    #[test]
    fn without_sources_only_exact_duplicates_go_and_known_diffs_stay() {
        assert_eq!(
            dropped_lines(RECORDING, false, &[]),
            vec![(5, "exact", 4), (9, "exact", 1)]
        );
        let known = [serde_json::json!({ "fn": "f", "args": [0, 5], "actual": { "ok": 1 } })];
        assert_eq!(
            dropped_lines(RECORDING, true, &known),
            vec![(1, "shape", 4), (5, "exact", 4), (9, "exact", 1)]
        );
    }

    #[test]
    fn shapes_keep_order_size_and_text_kind_apart() {
        let s = |v: Value| shape(&v);
        assert_ne!(
            s(serde_json::json!([1, 2, 3])),
            s(serde_json::json!([3, 1, 2]))
        );
        assert_ne!(
            s(serde_json::json!(5)),
            s(serde_json::json!(9_007_199_254_740_993_u64))
        );
        assert_ne!(s(serde_json::json!(5)), s(serde_json::json!(-5)));
        assert_ne!(s(serde_json::json!(1.0)), s(serde_json::json!(1.5)));
        assert_ne!(s(serde_json::json!("ab")), s(serde_json::json!("é")));
        assert_ne!(s(serde_json::json!("ab")), s(serde_json::json!(" ab")));
        assert_ne!(s(serde_json::json!("")), s(serde_json::json!(" ")));
        assert_eq!(s(serde_json::json!("ab")), s(serde_json::json!("cd")));
        assert_eq!(
            s(serde_json::json!({ "$num": "NaN" })),
            "$num:NaN".to_string()
        );
        assert_ne!(
            s(serde_json::json!({ "a": 1 })),
            s(serde_json::json!({ "b": 1 }))
        );
    }

    #[test]
    fn of_two_exact_duplicates_the_one_from_a_test_stays() {
        let text = concat!(
            r#"{"fn":"f","args":[1],"ok":1}"#,
            "\n",
            r#"{"fn":"f","args":[1],"ok":1,"from":{"source":"tests","line":2}}"#,
            "\n",
            r#"{"fn":"f","args":[1],"ok":1}"#,
            "\n",
        );
        assert_eq!(
            dropped_lines(text, true, &[]),
            vec![(1, "exact", 2), (3, "exact", 2)]
        );
    }

    #[test]
    fn a_class_scenario_is_never_merged_by_shape() {
        let text = concat!(
            r#"{"class":"C","ctor":[1],"calls":[],"results":[{"ok":true}]}"#,
            "\n",
            r#"{"class":"C","ctor":[2],"calls":[],"results":[{"ok":true}]}"#,
            "\n",
        );
        assert!(dropped_lines(text, true, &[]).is_empty());
    }

    #[test]
    fn a_torn_last_line_stops_the_minimizing() {
        let err = plan(
            "{\"fn\":\"f\",\"args\":[],\"ok\":1}\n{\"fn\":\"f\"",
            true,
            &[],
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("recording may be running"),
            "{err}"
        );
    }

    #[test]
    fn minimize_writes_only_when_asked_and_keeps_the_recording_trusted() {
        let dir = std::env::temp_dir().join(format!("ra-cases-minimize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CASES), RECORDING).unwrap();
        std::fs::write(
            dir.join(crate::recording::RECORDED_FROM),
            serde_json::json!({ "sources": true, "cases": 9, "cases_hash": "x" }).to_string(),
        )
        .unwrap();
        let dry = minimize(&dir, false).unwrap();
        let untouched = std::fs::read_to_string(dir.join(CASES)).unwrap();
        let wrote = minimize(&dir, true).unwrap();
        let after = std::fs::read_to_string(dir.join(CASES)).unwrap();
        let tampered = crate::recording::cases_tampered(&dir);
        let again = minimize(&dir, false).unwrap();
        let stats = read(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((dry.cases, dry.kept, dry.written), (9, 5, false));
        assert_eq!(untouched, RECORDING);
        assert!(wrote.written);
        assert_eq!(after.lines().count(), 5);
        assert!(after.contains(r#"{"fn":"f","args":[0,3000000000],"ok":0}"#));
        assert_eq!(tampered, None);
        assert!(again.dropped.is_empty());
        let text = minimize_text(&dry);
        assert!(text.contains("4 of 9 cases add nothing new"), "{text}");
        assert!(
            text.contains("line 1: generated, same shape and outcome (same as line 4)"),
            "{text}"
        );
        assert!(text.contains("run again with --write"), "{text}");
        assert_eq!(
            stats.functions[0].sources,
            BTreeMap::from([("generated".into(), 3), ("tests".into(), 2)])
        );
        assert!(super::text(&stats).contains("  from: generated 3, tests 2\n"));
    }
}
