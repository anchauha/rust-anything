//! What an agent reads stays inside a size, and what is left out stays retrievable.
//!
//! The rule comes from REA's agent result budget (morluto/rea,
//! `docs/reference/limits-and-recovery.md`): Claude Code moves an MCP result above 25,000 tokens
//! out of the model's context, and dense JSON runs at about 3 bytes per token, so a result whose
//! compact JSON is over 32,768 bytes (about 11,000 tokens) is delivered as the tool's summary
//! view with `delivery` facts. `analyze` on a 4,000-file TypeScript repository answered with
//! 1.1 MB and `obligations` with 9.2 MB, which no agent could read.
//!
//! The budget is a delivery budget, not a limit: it only chooses between the complete result and
//! its summary, and never refuses work or cuts a result. The complete result is kept in the user
//! cache under the SHA-256 of its JSON, and `result` (the tool and the CLI command) selects any
//! part of it by JSON pointer, filters a list by its fields and pages it, each answer held to the
//! same budget. When the result cannot be kept, the summary says why and that `detail:
//! "complete"` gives everything in one answer.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

/// Compact JSON bytes an answer may take before its summary is delivered instead.
pub const DEFAULT_BUDGET_BYTES: usize = 32_768;
/// Sets the budget for the MCP server and the CLI: a whole number of bytes, `0` for none.
pub const BUDGET_ENV: &str = "RUST_ANYTHING_RESULT_BUDGET_BYTES";
/// The estimate behind token figures: dense JSON measured about 2.9 bytes per token.
const BYTES_PER_TOKEN: usize = 3;
/// Kept results unused for this long are removed.
const KEEP_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Kept results take at most this much: the least recently used go first.
const CACHE_CAP: u64 = 256 << 20;
/// Room an answer of `result` keeps for its own fields around what it lists.
const ENVELOPE: usize = 1024;
/// How many items each list of a summary keeps, tried in order until the summary fits.
const ROWS: [usize; 6] = [50, 20, 10, 5, 2, 0];

/// Which delivery the caller asked for. The variants carry plain comments, not doc comments:
/// clap shows a possible value's doc comment as its help, and that alone switches the whole
/// `--help` of `analyze` and `obligations` to the long layout. The `--detail` help says what each
/// value does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Detail {
    // The complete result when it fits the budget, its summary otherwise.
    Auto,
    // The summary view, whatever the size.
    Summary,
    // Everything in one answer, whatever the size.
    Complete,
}

impl Detail {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "summary" => Ok(Self::Summary),
            "complete" => Ok(Self::Complete),
            _ => anyhow::bail!("`detail` must be auto, summary or complete, not `{value}`"),
        }
    }
}

/// The budget in effect, and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budget {
    /// `None`: every result is delivered complete unless the caller asks for the summary.
    pub bytes: Option<usize>,
    pub source: String,
}

impl Budget {
    pub fn from_env() -> Self {
        Self::from_seed(std::env::var(BUDGET_ENV).ok().as_deref())
    }

    /// An unset or empty seed is the default; `0` turns the budget off; a seed that is not a whole
    /// number also leaves delivery complete, and says so, rather than guessing a size.
    pub fn from_seed(seed: Option<&str>) -> Self {
        match seed.map(str::trim).filter(|s| !s.is_empty()) {
            None => Self {
                bytes: Some(DEFAULT_BUDGET_BYTES),
                source: "default".into(),
            },
            Some(seed) => match seed.parse::<usize>() {
                Ok(0) => Self {
                    bytes: None,
                    source: format!("{BUDGET_ENV}=0: off"),
                },
                Ok(n) => Self {
                    bytes: Some(n),
                    source: BUDGET_ENV.into(),
                },
                Err(_) => Self {
                    bytes: None,
                    source: format!(
                        "{BUDGET_ENV}={seed:?} is not a whole number of bytes: off, so results \
                         are delivered complete"
                    ),
                },
            },
        }
    }
}

/// The tools whose results have a summary view: their size grows with the repository.
pub fn has_summary(tool: &str) -> bool {
    view_schema(tool, &Value::Null).is_some()
}

/// The schema of a tool's summary view, from the complete result's own schema.
fn view_schema(tool: &str, complete: &Value) -> Option<String> {
    match tool {
        "analyze" | "obligations" | "obligations_check" => {}
        _ => return None,
    }
    let schema = complete["schema"]
        .as_str()
        .unwrap_or("rust-anything/result@1");
    Some(match schema.split_once('@') {
        Some((name, version)) => format!("{name}-summary@{version}"),
        None => format!("{schema}-summary"),
    })
}

/// A tool's result as the caller should read it: complete when it fits the budget or `complete`
/// was asked for, otherwise the summary view and the facts that lead to the rest. A tool without
/// a summary view is always delivered complete.
pub fn deliver(tool: &str, complete: Value, detail: Detail, budget: &Budget) -> Value {
    deliver_in(tool, complete, detail, budget, results_dir)
}

fn deliver_in(
    tool: &str,
    complete: Value,
    detail: Detail,
    budget: &Budget,
    dir: impl FnOnce() -> Result<PathBuf>,
) -> Value {
    if detail == Detail::Complete {
        return complete;
    }
    let Some(schema) = view_schema(tool, &complete) else {
        return complete;
    };
    let text = serde_json::to_string(&complete).unwrap_or_default();
    if detail == Detail::Auto && budget.bytes.is_none_or(|b| text.len() <= b) {
        return complete;
    }
    let kept = dir().and_then(|dir| retain_in(&dir, &text));
    let mut last = None;
    for rows in ROWS {
        let (view, omitted) = summary(tool, &complete, &schema, rows);
        let mut view = match view {
            Value::Object(map) => map,
            other => Map::from_iter([("summary".to_string(), other)]),
        };
        view.insert(
            "delivery".into(),
            delivery_facts(&text, budget, &omitted, &kept, detail),
        );
        let view = Value::Object(view);
        // Measured as delivered, facts included. With no budget (an explicit `summary`), the
        // fullest summary is the one.
        let size = serde_json::to_string(&view).map_or(usize::MAX, |t| t.len());
        if budget.bytes.is_none_or(|b| size <= b) {
            return view;
        }
        last = Some(omitted);
    }
    // Even the smallest summary is over the budget: the facts alone, with the way to page.
    let omitted = last.unwrap_or_default();
    Value::Object(Map::from_iter([
        ("schema".to_string(), json!(schema)),
        (
            "delivery".to_string(),
            delivery_facts(&text, budget, &omitted, &kept, detail),
        ),
    ]))
}

fn delivery_facts(
    text: &str,
    budget: &Budget,
    omitted: &[Value],
    kept: &Result<Retained>,
    detail: Detail,
) -> Value {
    let first = omitted.first().and_then(|o| o["at"].as_str()).unwrap_or("");
    let why = if detail == Detail::Summary {
        "the summary was asked for".to_string()
    } else {
        format!(
            "the complete result is {} bytes (about {} tokens), over the delivery budget of {} bytes",
            text.len(),
            text.len().div_ceil(BYTES_PER_TOKEN),
            budget.bytes.unwrap_or_default()
        )
    };
    let mut facts = json!({
        "complete": false,
        "budget_bytes": budget.bytes,
        "budget_source": budget.source,
        "complete_bytes": text.len(),
        "estimated_complete_tokens": text.len().div_ceil(BYTES_PER_TOKEN),
        "omitted": omitted,
    });
    match kept {
        Ok(kept) => {
            let mut arguments = json!({ "id": kept.id });
            if !first.is_empty() {
                arguments["pointer"] = json!(first);
            }
            facts["result_id"] = json!(kept.id);
            facts["retained"] = json!(kept.path);
            facts["next"] = json!({ "tool": "result", "arguments": arguments });
            facts["cli"] = json!(if first.is_empty() {
                format!("rust-anything result {}", kept.id)
            } else {
                format!("rust-anything result {} --pointer {first}", kept.id)
            });
            facts["note"] = json!(format!(
                "This is the summary: {why}. Every list above holds its first items, each with \
                 `at`, its JSON pointer in the complete result; `omitted` counts what was left out. \
                 Read any part with the `result` tool (`next` is the call for the first list left \
                 out; `pointer` selects, `match` filters a list by its fields, `offset` pages it), \
                 or call again with `detail: \"complete\"` for everything at once. The complete \
                 result is kept for 7 days."
            ));
        }
        Err(e) => {
            facts["retained"] = Value::Null;
            facts["retention_failure"] = json!(format!("{e:#}"));
            facts["rerun"] = json!({ "detail": "complete" });
            facts["note"] = json!(format!(
                "This is the summary: {why}, and it could not be kept for `result` \
                 (`retention_failure`). Call again with `detail: \"complete\"` (CLI `--detail \
                 complete`) for everything at once."
            ));
        }
    }
    facts
}

/// A tool's summary view at `rows` items per list, and what each list left out.
fn summary(tool: &str, complete: &Value, schema: &str, rows: usize) -> (Value, Vec<Value>) {
    let mut view = complete.clone();
    if tool == "analyze" {
        compact_analyze(&mut view);
    }
    let mut omitted = Vec::new();
    if let Value::Object(map) = &mut view {
        map.insert("schema".into(), json!(schema));
        for (key, value) in map.iter_mut() {
            let at = format!("/{}", escape(key));
            trim(value, &at, rows, 1, &mut omitted);
        }
    }
    (view, omitted)
}

/// `analyze` rows without what only a port of that unit needs: file lists, risk samples and
/// notes (kept for units that are blocked or kept in the original, where they are the reason),
/// counted instead. Units come in the plan's order of interest: `start_here` first, then by
/// priority.
fn compact_analyze(view: &mut Value) {
    let start: Vec<String> = view["start_here"]
        .as_array()
        .map(|s| {
            s.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if let Some(packages) = view["packages"].as_array_mut() {
        for (i, package) in packages.iter_mut().enumerate() {
            if let Some(p) = package.as_object_mut() {
                if let Some(units) = p.remove("units") {
                    p.insert(
                        "unit_count".into(),
                        json!(units.as_array().map_or(0, Vec::len)),
                    );
                }
                p.insert("at".into(), json!(format!("/packages/{i}")));
            }
        }
    }
    let Some(units) = view["units"].as_array_mut() else {
        return;
    };
    let mut rows: Vec<(usize, Value)> = units
        .iter()
        .enumerate()
        .map(|(i, unit)| (i, unit_row(unit, i)))
        .collect();
    let rank = |row: &Value| {
        let id = row["id"].as_str().unwrap_or_default();
        start.iter().position(|s| s == id).unwrap_or(usize::MAX)
    };
    rows.sort_by(|(ia, a), (ib, b)| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b["priority"].as_u64().cmp(&a["priority"].as_u64()))
            .then_with(|| ia.cmp(ib))
    });
    *units = rows.into_iter().map(|(_, row)| row).collect();
}

fn unit_row(unit: &Value, i: usize) -> Value {
    let mut row = Map::new();
    row.insert("id".into(), unit["id"].clone());
    row.insert("at".into(), json!(format!("/units/{i}")));
    for key in [
        "package",
        "wave",
        "status",
        "readiness",
        "priority",
        "loc",
        "bridge",
        "exports",
        "bridgeable",
        "parse_errors",
        "direct_tests",
        "fan_in",
        "seam",
    ] {
        if let Some(value) = unit.get(key) {
            row.insert(key.into(), value.clone());
        }
    }
    let count = |key: &str| unit[key].as_array().map_or(0, Vec::len);
    row.insert("file_count".into(), json!(count("files")));
    let risks: Vec<Value> = unit["risks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| json!({ "risk": r["risk"], "severity": r["severity"], "count": r["count"] }))
        .collect();
    row.insert("risks".into(), json!(risks));
    let reason_matters = matches!(unit["status"].as_str(), Some("blocked" | "keep"));
    if reason_matters {
        row.insert("notes".into(), unit["notes"].clone());
    } else {
        row.insert("note_count".into(), json!(count("notes")));
    }
    Value::Object(row)
}

/// Lists of the result's first two levels keep their first `rows` items, or the first `rows` of
/// each `family` when the items have one, so every family shows; each kept object gets `at`.
fn trim(value: &mut Value, at: &str, rows: usize, depth: usize, omitted: &mut Vec<Value>) {
    match value {
        Value::Array(items) => {
            let total = items.len();
            let mut taken: Vec<(usize, Value)> = Vec::new();
            let mut per_family: std::collections::HashMap<String, usize> = Default::default();
            for (i, item) in std::mem::take(items).into_iter().enumerate() {
                let family = item
                    .get("family")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let seen = per_family.entry(family).or_default();
                if *seen < rows {
                    *seen += 1;
                    taken.push((i, item));
                }
            }
            let listed = taken.len();
            *items = taken
                .into_iter()
                .map(|(i, mut item)| {
                    if let Value::Object(map) = &mut item
                        && !map.contains_key("at")
                    {
                        map.insert("at".into(), json!(format!("{at}/{i}")));
                    }
                    item
                })
                .collect();
            if listed < total {
                omitted.push(json!({ "at": at, "total": total, "listed": listed }));
            }
        }
        Value::Object(map) if depth < 2 => {
            for (key, value) in map.iter_mut() {
                let at = format!("{at}/{}", escape(key));
                trim(value, &at, rows, depth + 1, omitted);
            }
        }
        _ => {}
    }
}

/// A key as one reference token of a JSON pointer (RFC 6901).
fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// A complete result kept for `result`.
#[derive(Debug)]
pub struct Retained {
    pub id: String,
    pub path: PathBuf,
}

/// Where complete results are kept: `rust-anything/results` in the user cache, a folder only the
/// user can read.
pub fn results_dir() -> Result<PathBuf> {
    let dir = crate::cache::user_cache()
        .join("rust-anything")
        .join("results");
    private_dir(&dir)?;
    Ok(dir)
}

/// Makes `dir` if needed and refuses one that is a link or that its owner cannot make private.
fn private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let meta =
        std::fs::symlink_metadata(dir).with_context(|| format!("reading {}", dir.display()))?;
    if !meta.is_dir() {
        anyhow::bail!(
            "{} is not a folder (a link or a file is in its place)",
            dir.display()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o777 != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .with_context(|| format!("making {} private", dir.display()))?;
        }
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Keeps `text` under its SHA-256, written to a fresh file and renamed into place, so a link
/// planted at the name is replaced and never followed. The same result kept again reuses the
/// file. Old and least recently used results are then removed.
fn retain_in(dir: &Path, text: &str) -> Result<Retained> {
    if text.len() as u64 > CACHE_CAP {
        anyhow::bail!(
            "the complete result is {} bytes, more than the {} bytes kept results may take",
            text.len(),
            CACHE_CAP
        );
    }
    let id = sha256_hex(text.as_bytes());
    let path = dir.join(format!("{id}.json"));
    let reusable = std::fs::symlink_metadata(&path)
        .is_ok_and(|m| m.is_file() && m.len() == text.len() as u64)
        && std::fs::read(&path).is_ok_and(|bytes| sha256_hex(&bytes) == id);
    if reusable {
        touch(&path);
    } else {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp = dir.join(format!("{id}.{}.{nanos}.tmp", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let written = options
            .open(&tmp)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e).with_context(|| format!("keeping the result in {}", dir.display()));
        }
    }
    prune(dir, &path);
    Ok(Retained { id, path })
}

fn touch(path: &Path) {
    if let Ok(file) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Removes kept results unused for `KEEP_FOR` (stray temporary files after a day), then the
/// least recently used until the rest fit `CACHE_CAP`. `keep` stays.
fn prune(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut left: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        let tmp = name.ends_with(".tmp");
        if !meta.is_file() || !(tmp || name.ends_with(".json")) || path == keep {
            continue;
        }
        let used = meta.modified().unwrap_or(now);
        let age = now.duration_since(used).unwrap_or_default();
        let limit = if tmp {
            Duration::from_secs(24 * 60 * 60)
        } else {
            KEEP_FOR
        };
        if age > limit {
            let _ = std::fs::remove_file(&path);
        } else if !tmp {
            left.push((used, meta.len(), path));
        }
    }
    let keep_len = std::fs::metadata(keep).map_or(0, |m| m.len());
    let mut total: u64 = keep_len + left.iter().map(|(_, len, _)| len).sum::<u64>();
    left.sort();
    for (_, len, path) in left {
        if total <= CACHE_CAP {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// What `result` reads: a part of a kept result.
#[derive(Debug, Default)]
pub struct Select {
    pub id: String,
    /// A JSON pointer into the result; empty for the whole result.
    pub pointer: String,
    /// A list's items whose fields equal these values.
    pub matches: Vec<(String, Value)>,
    /// The first item of a list to give.
    pub offset: usize,
    /// At most this many items of a list.
    pub limit: Option<usize>,
}

/// `--match` and `match` values: `key=value`, where a value that reads as JSON (a number, `true`,
/// `null`, a quoted string) is that value and anything else is a string.
pub fn parse_match(text: &str) -> Result<(String, Value)> {
    let (key, value) = text
        .split_once('=')
        .with_context(|| format!("`match` must be `field=value`, not `{text}`"))?;
    let value = serde_json::from_str::<Value>(value)
        .ok()
        .filter(|v| !v.is_object() && !v.is_array())
        .unwrap_or_else(|| json!(value));
    Ok((key.to_string(), value))
}

/// A part of a kept result, held to the budget: a list gives the items that fit from `offset`
/// with `next_offset`, an object too large to give whole gives the outline of its keys, and
/// anything else is given whole.
pub fn select(sel: &Select, budget: &Budget) -> Result<Value> {
    select_in(&results_dir()?, sel, budget)
}

#[derive(serde::Serialize)]
struct ListedItem<'a> {
    at: &'a str,
    value: &'a Value,
}

fn select_in(dir: &Path, sel: &Select, budget: &Budget) -> Result<Value> {
    let id = sel.id.trim();
    if id.len() != 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        anyhow::bail!(
            "`id` must be the 64 hexadecimal digits `delivery.result_id` gives, not `{id}`"
        );
    }
    let path = dir.join(format!("{id}.json"));
    let regular = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
    let bytes = if regular {
        std::fs::read(&path).ok()
    } else {
        None
    };
    let Some(bytes) = bytes else {
        anyhow::bail!(
            "no kept result `{id}`: results are kept for 7 days and up to 256 MiB in all; run the \
             tool that gave it again"
        );
    };
    if sha256_hex(&bytes) != id {
        anyhow::bail!(
            "the kept result `{id}` was changed after it was written ({}); run the tool that gave \
             it again",
            path.display()
        );
    }
    touch(&path);
    let mut de = serde_json::Deserializer::from_slice(&bytes);
    de.disable_recursion_limit();
    let whole: Value = serde::Deserialize::deserialize(&mut de)
        .with_context(|| format!("reading the kept result {}", path.display()))?;
    let pointer = sel.pointer.trim();
    if !pointer.is_empty() && !pointer.starts_with('/') {
        anyhow::bail!("`pointer` must be empty or start with `/`, not `{pointer}`");
    }
    let Some(part) = whole.pointer(pointer) else {
        anyhow::bail!(
            "`pointer` {pointer} is not in the result{}",
            nearest(&whole, pointer)
        );
    };
    let room = budget.bytes.map(|b| b.saturating_sub(ENVELOPE));
    let mut answer = json!({ "id": id, "pointer": pointer });
    match part {
        Value::Array(items) => {
            let mut chosen: Vec<(usize, &Value)> = items
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    sel.matches
                        .iter()
                        .all(|(key, value)| item.get(key) == Some(value))
                })
                .collect();
            let total = chosen.len();
            if sel.offset > total {
                anyhow::bail!(
                    "`offset` must be at most {total} (the items that match), not {}",
                    sel.offset
                );
            }
            chosen.drain(..sel.offset);
            let cap = sel.limit.unwrap_or(usize::MAX);
            let mut used = 0;
            let mut listed = Vec::new();
            let mut first_over = None;
            for (i, item) in chosen {
                if listed.len() >= cap {
                    break;
                }
                let at = format!("{pointer}/{i}");
                let entry = ListedItem {
                    at: &at,
                    value: item,
                };
                let size = serde_json::to_string(&entry)?.len();
                let over = budget
                    .bytes
                    .filter(|_| room.is_some_and(|room| used + size + 1 > room));
                if let Some(bytes) = over {
                    first_over = listed.is_empty().then_some((at, item, size, bytes));
                    break;
                }
                listed.push(serde_json::to_value(entry)?);
                used += size + 1;
            }
            let count = listed.len() + usize::from(first_over.is_some());
            let next = sel.offset + count;
            if !sel.matches.is_empty() {
                answer["match"] = Value::Object(
                    sel.matches
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                );
            }
            answer["total"] = json!(total);
            answer["offset"] = json!(sel.offset);
            answer["listed"] = json!(count);
            answer["next_offset"] = if next < total {
                json!(next)
            } else {
                Value::Null
            };
            if let Some((at, item, size, bytes)) = first_over {
                let entry = ListedItem {
                    at: &at,
                    value: item,
                };
                listed.push(first_item_with_budget(&answer, entry, size, bytes)?);
            }
            answer["items"] = json!(listed);
        }
        _ if !sel.matches.is_empty() || sel.offset > 0 || sel.limit.is_some() => {
            anyhow::bail!(
                "`match`, `offset` and `limit` read a list, and {} is not one: select a list with \
                 `pointer`",
                if pointer.is_empty() {
                    "the result"
                } else {
                    pointer
                }
            );
        }
        Value::Object(_) => {
            let size = serde_json::to_string(part).map_or(usize::MAX, |t| t.len());
            if room.is_some_and(|room| size > room) {
                answer["bytes"] = json!(size);
                answer["outline"] = outline(part, pointer);
                answer["note"] = json!(
                    "Too large to give whole: select one of its keys with `pointer` (each entry's \
                     `at`)."
                );
            } else {
                answer["value"] = part.clone();
            }
        }
        // A string or a number is given whole: the budget never withholds a value.
        _ => answer["value"] = part.clone(),
    }
    Ok(answer)
}

/// The first entry of a page that alone is over the room: the entry itself when it fits the
/// total budget together with the actual envelope metadata, otherwise its outline, but only
/// when the outline serializes smaller than the entry.
fn first_item_with_budget(
    metadata: &Value,
    item: ListedItem<'_>,
    size: usize,
    budget: usize,
) -> Result<Value> {
    let mut envelope = metadata.clone();
    envelope["items"] = json!([]);
    let envelope = serde_json::to_string(&envelope)?.len();
    if envelope.saturating_add(size) <= budget {
        return Ok(serde_json::to_value(item)?);
    }
    // One item alone is over the budget: its outline, to select a part of it.
    let outlined = json!({ "at": item.at, "outline": outline(item.value, item.at) });
    if serde_json::to_string(&outlined)?.len() < size {
        return Ok(outlined);
    }
    Ok(serde_json::to_value(item)?)
}

/// The keys of an object, or the length of a list, with the size of each part.
fn outline(value: &Value, at: &str) -> Value {
    let size = |v: &Value| serde_json::to_string(v).map_or(0, |t| t.len());
    match value {
        Value::Object(map) => json!(
            map.iter()
                .map(|(key, v)| {
                    let mut entry = json!({ "key": key, "at": format!("{at}/{}", escape(key)), "bytes": size(v) });
                    if let Some(items) = v.as_array() {
                        entry["items"] = json!(items.len());
                    }
                    entry
                })
                .collect::<Vec<_>>()
        ),
        Value::Array(items) => json!({ "items": items.len(), "bytes": size(value) }),
        other => json!({ "bytes": size(other) }),
    }
}

/// Where a pointer that misses stops matching, and what is there instead.
fn nearest(whole: &Value, pointer: &str) -> String {
    let mut at = String::new();
    let mut here = whole;
    for token in pointer.split('/').skip(1) {
        let token = token.replace("~1", "/").replace("~0", "~");
        let next = match here {
            Value::Object(map) => map.get(&token),
            Value::Array(items) => token.parse::<usize>().ok().and_then(|i| items.get(i)),
            _ => None,
        };
        match next {
            Some(next) => {
                at = format!("{at}/{}", escape(&token));
                here = next;
            }
            None => break,
        }
    }
    let shown = if at.is_empty() {
        "the top"
    } else {
        at.as_str()
    };
    match here {
        Value::Object(map) => {
            let keys: Vec<&str> = map.keys().map(String::as_str).take(40).collect();
            format!(": {shown} has the keys {}", keys.join(", "))
        }
        Value::Array(items) => format!(": {shown} is a list of {} items", items.len()),
        _ => format!(": {shown} holds a value with no parts"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ra-delivery-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        private_dir(&dir).unwrap();
        dir
    }

    fn budget(bytes: usize) -> Budget {
        Budget {
            bytes: Some(bytes),
            source: "test".into(),
        }
    }

    /// An `obligations` ledger with `n` exports and two flags, as the ledger shapes it.
    fn ledger(n: usize) -> Value {
        let mut obligations: Vec<Value> = (0..n)
            .map(|i| {
                json!({ "id": format!("export:src/m{i}.ts#f{i}"), "family": "export",
                        "name": format!("f{i}"), "site": format!("src/m{i}.ts:1"),
                        "unit": null, "detail": null })
            })
            .collect();
        obligations.push(
            json!({ "id": "flag:--fast", "family": "flag", "name": "--fast",
                                 "site": "src/cli.ts:3", "unit": null, "detail": null }),
        );
        obligations.push(
            json!({ "id": "flag:--slow", "family": "flag", "name": "--slow",
                                 "site": "src/cli.ts:4", "unit": null, "detail": null }),
        );
        json!({
            "schema": "rust-anything/obligations@1",
            "language": "ts",
            "shape": "cli",
            "families": [{ "family": "export", "count": n }, { "family": "flag", "count": 2 }],
            "obligations": obligations,
            "unresolved": [],
        })
    }

    #[test]
    fn the_budget_comes_from_its_seed() {
        assert_eq!(Budget::from_seed(None).bytes, Some(DEFAULT_BUDGET_BYTES));
        assert_eq!(
            Budget::from_seed(Some("")).bytes,
            Some(DEFAULT_BUDGET_BYTES)
        );
        assert_eq!(Budget::from_seed(Some(" 4096 ")).bytes, Some(4096));
        assert_eq!(Budget::from_seed(Some("0")).bytes, None);
        // A seed that is not a number leaves everything complete, and says why.
        let bad = Budget::from_seed(Some("32k"));
        assert_eq!(bad.bytes, None);
        assert!(bad.source.contains("not a whole number"), "{}", bad.source);
    }

    #[test]
    fn a_result_that_fits_is_delivered_whole_and_nothing_is_kept() {
        let complete = ledger(3);
        let dir = scratch("fits");
        let got = deliver_in(
            "obligations",
            complete.clone(),
            Detail::Auto,
            &budget(DEFAULT_BUDGET_BYTES),
            || Ok(dir.clone()),
        );
        assert_eq!(got, complete);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_tool_without_a_summary_view_is_always_complete() {
        let big = json!({ "passed": true, "checks": vec!["x".repeat(100); 1000] });
        let got = deliver_in("gate", big.clone(), Detail::Summary, &budget(100), || {
            unreachable!("nothing is kept for a tool without a summary")
        });
        assert_eq!(got, big);
        assert!(!has_summary("gate"));
        assert!(has_summary("analyze"));
    }

    #[test]
    fn an_oversized_result_becomes_its_summary_and_every_family_shows() {
        let complete = ledger(5_000);
        let dir = scratch("summary");
        let got = deliver_in(
            "obligations",
            complete.clone(),
            Detail::Auto,
            &budget(8_192),
            || Ok(dir.clone()),
        );
        let text = serde_json::to_string(&got).unwrap();
        assert!(text.len() <= 8_192, "{} bytes", text.len());
        assert_eq!(got["schema"], "rust-anything/obligations-summary@1");
        let delivery = &got["delivery"];
        assert_eq!(delivery["complete"], false);
        assert_eq!(
            delivery["complete_bytes"],
            serde_json::to_string(&complete).unwrap().len()
        );
        // The flags come after 5,000 exports and are still listed.
        let listed = got["obligations"].as_array().unwrap();
        assert!(listed.iter().any(|o| o["family"] == "flag"), "{listed:?}");
        for row in listed {
            let at = row["at"].as_str().unwrap();
            let mut original = complete.pointer(at).unwrap().clone();
            let mut row = row.clone();
            row.as_object_mut().unwrap().remove("at");
            original.as_object_mut().unwrap().remove("at");
            assert_eq!(row, original, "{at} points at its own row");
        }
        let omitted = delivery["omitted"].as_array().unwrap();
        assert!(
            omitted
                .iter()
                .any(|o| o["at"] == "/obligations" && o["total"] == 5_002),
            "{omitted:?}"
        );
        // The complete result is kept, byte for byte, under its digest.
        let id = delivery["result_id"].as_str().unwrap();
        let kept = std::fs::read_to_string(dir.join(format!("{id}.json"))).unwrap();
        assert_eq!(kept, serde_json::to_string(&complete).unwrap());
        assert_eq!(delivery["next"]["tool"], "result");
        assert_eq!(delivery["next"]["arguments"]["pointer"], "/obligations");
    }

    #[test]
    fn complete_is_never_summarized_and_summary_is_always() {
        let complete = ledger(5_000);
        let dir = scratch("detail");
        let full = deliver_in(
            "obligations",
            complete.clone(),
            Detail::Complete,
            &budget(10),
            || unreachable!(),
        );
        assert_eq!(full, complete);
        let small = ledger(1);
        let summary = deliver_in(
            "obligations",
            small,
            Detail::Summary,
            &budget(DEFAULT_BUDGET_BYTES),
            || Ok(dir.clone()),
        );
        assert_eq!(summary["schema"], "rust-anything/obligations-summary@1");
        assert!(
            summary["delivery"]["note"]
                .as_str()
                .unwrap()
                .contains("asked for")
        );
    }

    #[test]
    fn a_summary_that_cannot_fit_gives_the_facts_and_the_way_to_page() {
        let dir = scratch("tiny");
        let got = deliver_in(
            "obligations",
            ledger(500),
            Detail::Auto,
            &budget(64),
            || Ok(dir.clone()),
        );
        assert_eq!(got.as_object().unwrap().len(), 2, "{got}");
        assert!(got["delivery"]["result_id"].is_string());
    }

    #[test]
    fn a_result_that_cannot_be_kept_says_so_and_how_to_get_it_whole() {
        let got = deliver_in(
            "obligations",
            ledger(5_000),
            Detail::Auto,
            &budget(8_192),
            || anyhow::bail!("no cache here"),
        );
        let delivery = &got["delivery"];
        assert!(delivery["result_id"].is_null());
        assert!(
            delivery["retention_failure"]
                .as_str()
                .unwrap()
                .contains("no cache here")
        );
        assert_eq!(delivery["rerun"]["detail"], "complete");
    }

    #[test]
    fn analyze_units_are_compacted_start_here_first() {
        let unit = |id: &str, priority: u32, status: &str| {
            json!({ "id": id, "package": "p", "files": ["a.ts", "b.ts"], "loc": 10, "wave": 1,
                    "readiness": 50, "status": status, "bridge": "napi-rs", "platforms": [],
                    "risks": [{ "risk": "regex-syntax", "severity": "high", "count": 3,
                                "samples": ["a.ts:1"] }],
                    "internal_deps": [], "workspace_deps": [], "external_deps": [],
                    "direct_tests": 0, "fan_in": 0, "density": 0.0, "priority": priority,
                    "exports": 1, "bridgeable": 1, "parse_errors": 0,
                    "notes": ["why it is what it is"] })
        };
        let complete = json!({
            "schema": "rust-anything/analyze@1", "language": "ts", "summary": { "units": 3 },
            "packages": [{ "name": "p", "units": ["low", "high", "start"] }],
            "units": [unit("low", 1, "ready"), unit("high", 90, "ready"), unit("start", 5, "blocked")],
            "start_here": ["start"], "dependencies": [],
        });
        let (view, _) = summary("analyze", &complete, "rust-anything/analyze-summary@1", 50);
        let ids: Vec<&str> = view["units"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["start", "high", "low"]);
        let start = &view["units"][0];
        assert_eq!(start["at"], "/units/2");
        assert_eq!(start["file_count"], 2);
        assert!(start["risks"][0].get("samples").is_none());
        // A blocked unit keeps its notes: they are the reason.
        assert_eq!(start["notes"][0], "why it is what it is");
        assert_eq!(view["units"][1]["note_count"], 1);
        assert_eq!(view["packages"][0]["unit_count"], 3);
        assert!(view["packages"][0].get("units").is_none());
    }

    fn kept(dir: &Path, value: &Value) -> String {
        retain_in(dir, &serde_json::to_string(value).unwrap())
            .unwrap()
            .id
    }

    #[test]
    fn result_pages_a_list_and_the_pages_join_into_the_list() {
        let dir = scratch("pages");
        let complete = ledger(2_000);
        let id = kept(&dir, &complete);
        let mut offset = 0;
        let mut joined = Vec::new();
        let mut calls = 0;
        loop {
            let sel = Select {
                id: id.clone(),
                pointer: "/obligations".into(),
                offset,
                ..Default::default()
            };
            let page = select_in(&dir, &sel, &budget(4_096)).unwrap();
            assert!(serde_json::to_string(&page).unwrap().len() <= 4_096);
            for item in page["items"].as_array().unwrap() {
                assert_eq!(
                    complete.pointer(item["at"].as_str().unwrap()),
                    Some(&item["value"])
                );
                joined.push(item["value"].clone());
            }
            calls += 1;
            match page["next_offset"].as_u64() {
                Some(next) => offset = usize::try_from(next).unwrap(),
                None => break,
            }
        }
        assert!(calls > 1);
        assert_eq!(&Value::Array(joined), &complete["obligations"]);
    }

    #[test]
    fn result_filters_a_list_by_its_fields() {
        let dir = scratch("match");
        let id = kept(&dir, &ledger(500));
        let sel = Select {
            id,
            pointer: "/obligations".into(),
            matches: vec![parse_match("family=flag").unwrap()],
            ..Default::default()
        };
        let got = select_in(&dir, &sel, &budget(DEFAULT_BUDGET_BYTES)).unwrap();
        assert_eq!(got["total"], 2);
        assert_eq!(got["items"][0]["at"], "/obligations/500");
        assert_eq!(got["items"][1]["value"]["name"], "--slow");
        assert!(got["next_offset"].is_null());
    }

    #[test]
    fn result_outlines_an_object_too_large_to_give() {
        let dir = scratch("outline");
        let id = kept(&dir, &ledger(2_000));
        let sel = Select {
            id: id.clone(),
            ..Default::default()
        };
        let got = select_in(&dir, &sel, &budget(4_096)).unwrap();
        let keys: Vec<&str> = got["outline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["key"].as_str().unwrap())
            .collect();
        assert!(keys.contains(&"obligations"), "{got}");
        let small = select_in(
            &dir,
            &Select {
                id,
                pointer: "/families".into(),
                ..Default::default()
            },
            &budget(4_096),
        )
        .unwrap();
        // A list gives its items; an object that fits is given whole.
        assert_eq!(small["items"][1]["value"]["family"], "flag");
        let row = select_in(
            &dir,
            &Select {
                id: small["id"].as_str().unwrap().to_string(),
                pointer: "/obligations/2000".into(),
                ..Default::default()
            },
            &budget(4_096),
        )
        .unwrap();
        assert_eq!(row["value"]["name"], "--fast");
    }

    #[test]
    fn result_refuses_a_bad_id_a_missing_one_and_an_edited_one() {
        let dir = scratch("refuse");
        let b = budget(DEFAULT_BUDGET_BYTES);
        let err = |sel: Select| format!("{:#}", select_in(&dir, &sel, &b).unwrap_err());
        // Not hex: nothing outside the folder can be named.
        let bad = err(Select {
            id: "../../etc/passwd".into(),
            ..Default::default()
        });
        assert!(bad.starts_with("`id` must be"), "{bad}");
        let missing = err(Select {
            id: "a".repeat(64),
            ..Default::default()
        });
        assert!(missing.starts_with("no kept result"), "{missing}");
        let id = kept(&dir, &ledger(3));
        std::fs::write(dir.join(format!("{id}.json")), b"{\"edited\":true}").unwrap();
        let edited = err(Select {
            id,
            ..Default::default()
        });
        assert!(edited.contains("was changed"), "{edited}");
    }

    #[test]
    fn result_says_where_a_pointer_stops_matching() {
        let dir = scratch("nearest");
        let id = kept(&dir, &ledger(3));
        let got = select_in(
            &dir,
            &Select {
                id,
                pointer: "/obligations/99".into(),
                ..Default::default()
            },
            &budget(DEFAULT_BUDGET_BYTES),
        )
        .unwrap_err();
        assert!(
            format!("{got:#}").contains("/obligations is a list of 5 items"),
            "{got:#}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_planted_at_the_name_is_replaced_not_followed() {
        let dir = scratch("link");
        let outside = dir
            .join("..")
            .join(format!("ra-delivery-outside-{}", std::process::id()));
        std::fs::write(&outside, "keep me").unwrap();
        let text = serde_json::to_string(&ledger(2)).unwrap();
        let id = sha256_hex(text.as_bytes());
        std::os::unix::fs::symlink(&outside, dir.join(format!("{id}.json"))).unwrap();
        retain_in(&dir, &text).unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep me");
        let kept = dir.join(format!("{id}.json"));
        assert!(std::fs::symlink_metadata(&kept).unwrap().is_file());
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), text);
        let _ = std::fs::remove_file(outside);
    }

    #[cfg(unix)]
    #[test]
    fn the_results_folder_is_private_and_never_a_link() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("private");
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let link = dir.with_extension("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        let err = private_dir(&link).unwrap_err();
        assert!(format!("{err:#}").contains("not a folder"), "{err:#}");
        let _ = std::fs::remove_file(link);
    }

    #[test]
    fn old_results_are_removed_and_the_one_just_kept_stays() {
        let dir = scratch("prune");
        let old = dir.join(format!("{}.json", "b".repeat(64)));
        std::fs::write(&old, "{}").unwrap();
        let file = std::fs::OpenOptions::new().append(true).open(&old).unwrap();
        file.set_modified(SystemTime::now() - KEEP_FOR - Duration::from_secs(60))
            .unwrap();
        drop(file);
        let id = kept(&dir, &ledger(1));
        assert!(!old.exists());
        assert!(dir.join(format!("{id}.json")).exists());
    }
}
