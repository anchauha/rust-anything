//! Hand-written copies of standard-library routines: where the original calls a routine such as
//! `path.extname` and the port splits on the last `.` by hand, the copy usually differs on the
//! routine's edge cases (`..png`, `.bashrc`). Each routine is a row of [`ROUTINES`]: a pattern for
//! the original's call, one for the port's hand-written version, and the inputs where they part.
//! Both have to be found in the unit, so the list stays precise; add a row to extend it.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::bridge::Manifest;
use crate::gate::Check;

pub struct Routine {
    /// What the routine does, as a finding names it.
    pub what: &'static str,
    /// The original's call, in any of the languages the tool reads.
    pub original: &'static str,
    /// A hand-written version in the port's Rust.
    pub port: &'static str,
    /// Inputs where a hand-written version and the routine usually differ.
    pub edges: &'static str,
}

pub const ROUTINES: &[Routine] = &[
    Routine {
        what: "file extension split",
        original: r"\b(?:path\.extname|os\.path\.splitext|File\.extname|filepath\.Ext|path\.Ext|Path\.GetExtension|pathinfo)\s*\(",
        port: r#"\.(?:rsplit_once|rfind|rsplitn|rsplit)\(\s*(?:2\s*,\s*)?(?:'\.'|"\.")|\.split\(\s*(?:'\.'|"\.")\s*\)\.(?:last|next_back)\(\)"#,
        edges: r#""..png", ".bashrc", "a.b/c", "file.", "archive.tar.gz""#,
    },
    Routine {
        what: "file basename split",
        original: r"\bbasename\s*\(|\b(?:filepath|path)\.Base\(|\bPath\.GetFileName\(",
        port: r#"\.(?:rsplit_once|rfind|rsplitn|rsplit)\(\s*(?:2\s*,\s*)?(?:'/'|"/")|\.split\(\s*(?:'/'|"/")\s*\)\.(?:last|next_back)\(\)"#,
        edges: r#""dir/", "/", "", "a//b", "C:\\x""#,
    },
    Routine {
        what: "path join",
        original: r"\b(?:path\.join|os\.path\.join|File\.join|filepath\.Join|path\.Join|Path\.Combine|Paths\.get)\s*\(",
        port: r#"format!\(\s*"[^"]*\{[^"{}]*\}/\{[^"{}]*\}|\.join\(\s*"/"\s*\)|\.push_str\(\s*"/"\s*\)|\.push\(\s*'/'\s*\)"#,
        edges: r#"("a/", "b"), ("a", "/b"), ("", "b"), ("a", "..")"#,
    },
    Routine {
        what: "whitespace trim",
        original: r"\.trim\(\)|\.strip\(\)|\.strip(?:[^\w(?!]|$)|\bstrings\.TrimSpace\(|\.Trim\(\)|\btrim\(\s*\$",
        port: r"trim(?:_start|_end)?_matches\(\s*(?:&?\[[^\]]*(?:' '|'\\[tnr]')|' '|'\\[tnr]'|\|[^|]*\|[^)]*(?:' '|'\\[tnr]'|is_(?:ascii_)?whitespace))",
        edges: r#""\u{a0}x" (no-break space), "\u{feff}x" (BOM), "\u{2028}x", "\r\n\tx\u{b}""#,
    },
    Routine {
        what: "case-insensitive compare",
        original: r"\bstrings\.EqualFold\(|\bcasecmp\??\s*\(|\bequalsIgnoreCase\(|\bstrn?casecmp\(|\b(?:Ordinal|InvariantCulture|CurrentCulture)IgnoreCase\b|\bignoreCase\s*=\s*true|\.casefold\(\)",
        port: r"to_(?:ascii_)?(?:lower|upper)case\(\)\s*==|==\s*[\w.&*()]*\.to_(?:ascii_)?(?:lower|upper)case\(\)",
        edges: r#""ß" and "SS", "İ" and "i", "K" (Kelvin sign) and "k", "ﬀ" and "FF""#,
    },
    Routine {
        what: "URL encoding",
        original: r"\b(?:encodeURIComponent|encodeURI|quote_plus|quote|urlencode|rawurlencode|CGI\.escape|URI\.encode_www_form_component|ERB::Util\.url_encode|URLEncoder\.encode|url\.QueryEscape|url\.PathEscape|Uri\.EscapeDataString|WebUtility\.UrlEncode)\s*\(",
        port: r"%\{[^}]*:0?2[xX]\}",
        edges: r#"" " (%20 or +), "~", "!*'()", "é" (two UTF-8 bytes), "/""#,
    },
    Routine {
        what: "integer parsing with a radix",
        original: r"\bparseInt\s*\([^,()]*,|\bint\s*\([^,()]*,\s*\w+\s*\)|\.to_i\(\s*\d+\s*\)|\bInteger\s*\([^,()]*,\s*\d+|\bstrconv\.Parse(?:Int|Uint)\(|\b(?:Integer\.parseInt|Long\.parseLong|Integer\.valueOf)\s*\([^,()]*,|\bstrtou?ll?\s*\(|\bConvert\.ToU?Int(?:16|32|64)\s*\([^,()]*,|\b(?:hexdec|bindec|octdec)\s*\(|\bintval\s*\([^,()]*,|\.to(?:Int|Long)\(\s*\d+\s*\)",
        port: r"\.to_digit\(",
        edges: r#"" 12", "12px", "0x1f" (radix 16), "+5", "-0", "", "1_000""#,
    },
];

static COMPILED: LazyLock<Vec<(Regex, Regex)>> = LazyLock::new(|| {
    ROUTINES
        .iter()
        .map(|r| {
            (
                Regex::new(r.original).expect("a ROUTINES original pattern"),
                Regex::new(r.port).expect("a ROUTINES port pattern"),
            )
        })
        .collect()
});

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub what: &'static str,
    /// `file:line` in the port, relative to the crate.
    pub port_at: String,
    /// The hand-written code.
    pub port_code: String,
    /// `file:line` of the original's first call, relative to the repository.
    pub original_at: String,
    /// The call.
    pub original_call: String,
    pub edges: &'static str,
}

impl Finding {
    pub fn line(&self) -> String {
        format!(
            "{}: hand-written {} (`{}`) where the original calls `{}` ({}); the routine's edge \
             cases decide what the port must return, so record cases such as {} or follow its \
             rules exactly",
            self.port_at,
            self.what,
            self.port_code,
            self.original_call,
            self.original_at,
            self.edges
        )
    }
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//") || t.starts_with('#') || t.starts_with('*') || t.starts_with("/*")
}

fn relative(path: &Path, base: &Path) -> String {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (real_path, real_base) = (real(path), real(base));
    path.strip_prefix(base)
        .or_else(|_| real_path.strip_prefix(&real_base))
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The first call of each routine in the original's files: its place and text.
fn original_calls(files: &[PathBuf], root: &Path) -> Vec<Option<(String, String)>> {
    let mut found: Vec<Option<(String, String)>> = vec![None; ROUTINES.len()];
    for file in files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !is_comment(l)) {
            for (i, (original, _)) in COMPILED.iter().enumerate() {
                if found[i].is_some() {
                    continue;
                }
                if let Some(m) = original.find(line) {
                    let call = m
                        .as_str()
                        .trim_end_matches(['(', ' '])
                        .trim_start_matches('.');
                    found[i] = Some((format!("{}:{}", relative(file, root), n + 1), call.into()));
                }
            }
        }
    }
    found
}

/// Every hand-written copy in `port_files` of a routine the original calls in `original_files`.
pub fn find(
    crate_dir: &Path,
    port_files: &[PathBuf],
    root: &Path,
    original_files: &[PathBuf],
) -> Vec<Finding> {
    let calls = original_calls(original_files, root);
    if calls.iter().all(Option::is_none) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for file in port_files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !is_comment(l)) {
            for (i, (_, port)) in COMPILED.iter().enumerate() {
                let (Some((original_at, original_call)), Some(m)) = (&calls[i], port.find(line))
                else {
                    continue;
                };
                findings.push(Finding {
                    what: ROUTINES[i].what,
                    port_at: format!("{}:{}", relative(file, crate_dir), n + 1),
                    port_code: m.as_str().trim().trim_start_matches('.').to_string(),
                    original_at: original_at.clone(),
                    original_call: original_call.clone(),
                    edges: ROUTINES[i].edges,
                });
            }
        }
    }
    findings
}

/// What `gate` does with the findings: a failed `stdlib copies` check when `gate-settings.json`
/// sets `block_stdlib_copies`, otherwise one note each.
pub fn check(
    crate_dir: &Path,
    manifest: &Manifest,
    port_files: &[PathBuf],
    original_files: &[PathBuf],
    notes: &mut Vec<String>,
) -> Option<Check> {
    let findings = find(crate_dir, port_files, &manifest.root, original_files);
    if findings.is_empty() {
        return None;
    }
    let block = crate::gate_settings::Settings::load(crate_dir)
        .ok()
        .flatten()
        .is_some_and(|s| s.block_stdlib_copies);
    if !block {
        notes.extend(findings.iter().map(Finding::line));
        return None;
    }
    Some(Check {
        name: "stdlib copies",
        passed: false,
        detail: findings
            .iter()
            .map(Finding::line)
            .collect::<Vec<_>>()
            .join("\n"),
        fix: Some(format!(
            "make each copy follow the routine's rules and record cases for its edge inputs; \
             `block_stdlib_copies: false` in {} lists them as notes instead",
            crate::gate_settings::FILE
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(original: &str, port: &str) -> Vec<&'static str> {
        let dir = std::env::temp_dir().join(format!(
            "rust-anything-stdlib-copies-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("t")
                .replace("::", "-")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("orig.src"), original).unwrap();
        std::fs::write(dir.join("src/port.rs"), port).unwrap();
        let found = find(
            &dir,
            &[dir.join("src/port.rs")],
            &dir,
            &[dir.join("orig.src")],
        );
        let _ = std::fs::remove_dir_all(&dir);
        found.into_iter().map(|f| f.what).collect()
    }

    #[test]
    fn every_routine_is_found_where_the_original_calls_it_and_the_port_writes_it() {
        let pairs = [
            (
                "const ext = path.extname(name)",
                "let ext = name.rsplit_once('.').map(|(_, e)| e);",
                "file extension split",
            ),
            (
                "stem, ext = os.path.splitext(name)",
                "let dot = name.rfind(\".\");",
                "file extension split",
            ),
            (
                "base = File.basename(path)",
                "let base = path.split('/').last().unwrap_or(\"\");",
                "file basename split",
            ),
            (
                "return filepath.Join(dir, name)",
                "format!(\"{dir}/{name}\")",
                "path join",
            ),
            (
                "name = s.strip",
                "s.trim_matches(&[' ', '\\t'][..])",
                "whitespace trim",
            ),
            (
                "return s.trim()",
                "s.trim_start_matches(|c: char| c == ' ' || c == '\\n')",
                "whitespace trim",
            ),
            (
                "if strings.EqualFold(a, b) {",
                "if a.to_lowercase() == b.to_lowercase() {",
                "case-insensitive compare",
            ),
            (
                "return encodeURIComponent(s)",
                "out.push_str(&format!(\"%{:02X}\", b));",
                "URL encoding",
            ),
            (
                "n = int(text, 16)",
                "let d = c.to_digit(16)?;",
                "integer parsing with a radix",
            ),
        ];
        for (original, port, what) in pairs {
            assert_eq!(hits(original, port), [what], "{original} / {port}");
        }
    }

    #[test]
    fn nothing_is_found_unless_both_sides_are_there() {
        for (original, port) in [
            (
                "const ext = name.slice(name.lastIndexOf('.'))",
                "name.rsplit_once('.')",
            ),
            (
                "const ext = path.extname(name)",
                "Path::new(&name).extension()",
            ),
            ("// path.extname(name)", "name.rsplit_once('.')"),
            ("const ext = path.extname(name)", "// name.rsplit_once('.')"),
            ("s = s.strip('\"')", "s.trim_matches('\"')"),
            ("return s.trim()", "s.trim_matches(|c| c == '\"')"),
            (
                "a.lower() == b.lower()",
                "a.to_lowercase() == b.to_lowercase()",
            ),
            ("return parseInt(s)", "c.to_digit(10)"),
        ] {
            assert!(hits(original, port).is_empty(), "{original} / {port}");
        }
    }

    #[test]
    fn every_pattern_compiles() {
        assert_eq!(COMPILED.len(), ROUTINES.len());
    }

    #[test]
    fn findings_are_notes_unless_the_crate_blocks_them() {
        let root =
            std::env::temp_dir().join(format!("rust-anything-stdlib-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("names.py"),
            "import os\n\n\ndef ext(name: str) -> str:\n    return os.path.splitext(name)[1]\n",
        )
        .unwrap();
        let crate_dir = root.join("rust/names-rs");
        crate::bridge::bridge(&crate::bridge::Options {
            root: &root,
            unit: "names.py",
            kind: None,
            out: Some(crate_dir.clone()),
            name: Some("names-rs".into()),
            force: false,
            keep: Vec::new(),
            lang: None,
            batch: Vec::new(),
            as_json: Vec::new(),
            allocator: Default::default(),
        })
        .unwrap();
        std::fs::write(
            crate_dir.join("src/port.rs"),
            "pub fn ext(name: String) -> Result<String, String> {\n    \
             Ok(name.rfind('.').map(|i| name[i..].to_string()).unwrap_or_default())\n}\n",
        )
        .unwrap();
        let manifest = Manifest::load(&crate_dir).unwrap();
        let ports = [crate_dir.join("src/port.rs")];
        let originals = [root.join("names.py")];
        let mut notes = Vec::new();
        assert!(check(&crate_dir, &manifest, &ports, &originals, &mut notes).is_none());
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with(
                "src/port.rs:2: hand-written file extension split (`rfind('.'`) where the \
                 original calls `os.path.splitext` (names.py:5)"
            ),
            "{}",
            notes[0]
        );
        std::fs::write(
            crate_dir.join(crate::gate_settings::FILE),
            r#"{ "block_stdlib_copies": true }"#,
        )
        .unwrap();
        let mut notes = Vec::new();
        let blocked = check(&crate_dir, &manifest, &ports, &originals, &mut notes).unwrap();
        assert!(!blocked.passed);
        assert!(notes.is_empty());
        assert!(blocked.detail.contains("\"..png\""), "{}", blocked.detail);
        let _ = std::fs::remove_dir_all(root);
    }
}
