//! What tools read from `--json`: results carry the time and the port version where applicable,
//! `map` says which units are on, `clean` says why it removed nothing, a failure under `--json` is
//! JSON on stdout, and `--version --json` lists the schemas. The gate's saved result, its events
//! and `report.json` need a recorded port; they are checked where one is built, in `tests/fuzz.rs`
//! and `tests/report.rs`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use rust_anything::walk::Canonical;
use rust_anything::{bridge, state};
use serde_json::Value;

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            copy_tree(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

fn bridged(name: &str) -> (PathBuf, PathBuf) {
    let repo =
        std::env::temp_dir().join(format!("rust-anything-json-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mini"),
        &repo,
    );
    let repo = repo.canonical().unwrap();
    let crate_dir = repo.join("rust/util-rs");
    bridge::bridge(&bridge::Options {
        root: &repo,
        unit: "packages/a/src/util.ts",
        kind: None,
        out: Some(crate_dir.clone()),
        name: None,
        force: false,
        keep: Vec::new(),
        lang: None,
        batch: Vec::new(),
        as_json: Vec::new(),
        allocator: Default::default(),
    })
    .unwrap();
    // A stand-in for the built module: `enable` loads it before it edits a file.
    std::fs::write(
        crate_dir.join("index.cjs"),
        "exports.rangeOf = () => 0\nexports.words = () => 0\nexports.count = () => 0\n",
    )
    .unwrap();
    (repo, crate_dir)
}

fn run(args: &[&str], path: Option<&Path>) -> Output {
    let mut cmd = common::cli();
    cmd.args(args);
    if let Some(p) = path {
        cmd.arg(p);
    }
    cmd.output().unwrap()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

fn map(repo: &Path) -> Value {
    let out = run(&["map", "--json"], Some(repo));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    json(&out)
}

fn is_time(v: &Value) -> bool {
    regex::Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$")
        .unwrap()
        .is_match(v.as_str().unwrap_or_default())
}

#[test]
fn version_json_lists_the_schema_of_every_output() {
    let out = run(&["--version", "--json"], None);
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["name"], "rust-anything");
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    let schemas = v["schemas"].as_object().expect("schema map");
    for command in state::SCHEMAS {
        assert_eq!(schemas[command], state::schema(command), "{command}");
    }

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mini");
    let analysis = run(&["analyze", "--json"], Some(&fixture));
    assert!(
        analysis.status.success(),
        "{}",
        String::from_utf8_lossy(&analysis.stderr)
    );
    let analysis = json(&analysis);
    let analysis_schema = analysis["schema"].as_str().expect("analyze schema");
    assert_eq!(schemas["analyze"], analysis_schema);
    assert_eq!(schemas.len(), state::SCHEMAS.len());

    for args in [["-V", "--json"], ["--json", "-V"]] {
        let short = run(&args, None);
        assert!(
            short.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&short.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&short.stdout),
            String::from_utf8_lossy(&out.stdout),
            "{args:?}"
        );
    }

    for flag in ["--version", "-V"] {
        let plain = run(&[flag], None);
        assert!(plain.status.success(), "{flag}");
        assert_eq!(
            String::from_utf8_lossy(&plain.stdout).trim(),
            format!("rust-anything {}", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
}

#[test]
fn spec_approve_json_uses_its_advertised_schema() {
    let root = common::Scratch::new(std::env::temp_dir().join(format!(
        "rust-anything-json-spec-approve-{}",
        std::process::id()
    )));
    let app = root.join("greet");
    let new = run(&["new"], Some(&app));
    assert!(new.status.success(), "{new:?}");

    let out = run(&["spec", "approve", "--json"], Some(&app));
    assert!(out.status.success(), "{out:?}");
    let approval = json(&out);
    let version = json(&run(&["--version", "--json"], None));
    assert_eq!(approval["schema"], "rust-anything/spec-approve@1");
    assert_eq!(approval["schema"], version["schemas"]["spec-approve"]);

    let saved: Value =
        serde_json::from_slice(&std::fs::read(app.join(rust_anything::spec::APPROVED)).unwrap())
            .unwrap();
    assert_eq!(saved["schema"], "rust-anything/spec-approved@1");
    assert_eq!(saved["schema"], version["schemas"]["spec-approved"]);
}

#[test]
fn map_says_which_units_are_on_and_which_port_version_it_saw() {
    let (repo, crate_dir) = bridged("map");
    let before = map(&repo);
    assert_eq!(before["schema"], "rust-anything/map@1");
    let port = &before["ports"][0];
    assert_eq!(port["language"], "ts");
    assert_eq!(port["language_name"], "TypeScript/JavaScript");
    assert_eq!(port["enabled"], false);
    let version = port["port"].as_str().unwrap().to_string();
    assert_eq!(version.len(), 16);
    assert!(port.get("last_gate").is_none());

    // `enable` loads the module before it says On: a stand-in takes the place of the build.
    std::fs::write(
        crate_dir.join("index.cjs"),
        "exports.rangeOf = () => 0\nexports.words = () => 0\nexports.count = () => 0\n",
    )
    .unwrap();
    let on = run(&["enable", "--force", "--json"], Some(&crate_dir));
    assert!(
        on.status.success(),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    let on = json(&on);
    assert_eq!(on["schema"], "rust-anything/enable@1");
    assert!(is_time(&on["at"]), "{on}");
    assert_eq!(map(&repo)["ports"][0]["enabled"], true);

    let port_rs = crate_dir.join("src/port.rs");
    let text = std::fs::read_to_string(&port_rs).unwrap();
    std::fs::write(&port_rs, text + "\n// changed\n").unwrap();
    let after = map(&repo);
    assert_ne!(
        after["ports"][0]["port"], version,
        "editing port.rs is a new port version"
    );

    let off = json(&run(&["disable", "--json"], Some(&crate_dir)));
    assert_eq!(off["schema"], "rust-anything/disable@1");
    assert_eq!(map(&repo)["ports"][0]["enabled"], false);
    std::fs::remove_dir_all(&repo).unwrap();
}

#[test]
fn a_failure_under_json_from_usage_is_json_on_stdout() {
    for args in [
        vec!["gate", "--json", "--held-out-cases", "many"],
        vec!["analyze", ".", "--json", "--lang", "klingon"],
    ] {
        let out = run(&args, None);
        assert_eq!(out.status.code(), Some(2));
        let v = json(&out);
        assert_eq!(v["schema"], "rust-anything/error@1");
        assert_eq!(v["error"]["code"], "usage");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            v["error"]["message"],
            stderr
                .lines()
                .next()
                .unwrap()
                .strip_prefix("error: ")
                .unwrap()
        );
        let plain: Vec<_> = args.into_iter().filter(|arg| *arg != "--json").collect();
        let out = run(&plain, None);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty(), "without --json stdout stays empty");
    }

    let out = run(&["app", "wire", "--json"], None);
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["schema"], "rust-anything/error@1");
    assert_eq!(v["error"]["code"], "usage");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("<REPO>"), "{message}");
    assert!(message.contains("<UNIT>"), "{message}");
    let plain = run(&["app", "wire"], None);
    assert_eq!(plain.status.code(), Some(2));
    assert!(plain.stdout.is_empty(), "without --json stdout stays empty");
}

#[test]
fn a_failure_under_json_is_json_on_stdout() {
    for args in [["gate", "--json"], ["diff", "--json"]] {
        let out = run(&args, Some(Path::new("/no/such/rust-anything-crate")));
        assert_eq!(out.status.code(), Some(2));
        let v = json(&out);
        assert_eq!(v["schema"], "rust-anything/error@1");
        assert_eq!(v["error"]["code"], "not_bridged", "{args:?}: {v}");
        assert!(
            v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("rust-anything bridge")
        );
        assert!(String::from_utf8_lossy(&out.stderr).starts_with("error: "));
    }
    let plain = run(&["gate"], Some(Path::new("/no/such/rust-anything-crate")));
    assert!(plain.stdout.is_empty(), "without --json stdout stays empty");
}

/// `clean` leaves a folder `CARGO_TARGET_DIR` names alone and asks for `--force` in words. The
/// JSON said `"removed": false` with nothing saying why, so a refused run and a `--dry-run`
/// measurement came out byte for byte the same and both exited 0 (#1613).
#[test]
fn clean_json_says_why_it_removed_nothing() {
    let scratch = common::Scratch::new(
        std::env::temp_dir().join(format!("rust-anything-json-clean-{}", std::process::id())),
    );
    let shared = scratch.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("file"), "x").unwrap();

    // `CARGO_TARGET_DIR` in the child only: it decides the folder `clean` works on.
    let clean = |flags: &[&str]| -> Output {
        let mut cmd = common::cli();
        cmd.arg("clean")
            .args(flags)
            .env("CARGO_TARGET_DIR", &shared);
        cmd.output().unwrap()
    };

    let out = clean(&["--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let refused = json(&out);
    assert_eq!(refused["removed"], false, "{refused}");
    assert_eq!(refused["from_env"], true, "{refused}");
    assert_eq!(refused["dry_run"], false, "{refused}");
    assert_eq!(refused["next"], "rust-anything clean --force", "{refused}");
    assert!(shared.join("file").is_file(), "the file was left alone");

    let out = clean(&[]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    let bytes = refused["bytes"].as_u64().unwrap();
    assert_eq!(
        text.trim_end_matches('\n'),
        format!(
            "{} ({}) is CARGO_TARGET_DIR, which other cargo projects may share; pass --force to remove it",
            shared.display(),
            rust_anything::cache::human(bytes)
        ),
        "the text names the reason the JSON now carries"
    );

    let measured = json(&clean(&["--dry-run", "--json"]));
    assert_eq!(measured["dry_run"], true, "{measured}");
    assert_ne!(measured, refused, "a measurement is not a refusal");
    assert!(shared.join("file").is_file(), "a dry run removes nothing");

    let forced = json(&clean(&["--force", "--json"]));
    assert_eq!(forced["removed"], true, "{forced}");
    assert!(forced.get("next").is_none(), "removed, so nothing is next");
    assert!(!shared.join("file").exists(), "the file is gone");
}

#[test]
fn result_failures_emit_error_json_on_stdout() {
    let usage = run(&["result"], None);
    assert_eq!(usage.status.code(), Some(2));
    let v = json(&usage);
    assert_eq!(v["schema"], "rust-anything/error@1");
    assert_eq!(v["error"]["code"], "usage");

    let scratch = common::Scratch::new(
        std::env::temp_dir().join(format!("rust-anything-json-result-{}", std::process::id())),
    );
    let mut cmd = common::cli();
    cmd.args(["result", &"c".repeat(64)])
        .env("HOME", &scratch.0)
        .env("XDG_CACHE_HOME", &scratch.0)
        .env("LOCALAPPDATA", &scratch.0)
        .env("USERPROFILE", &scratch.0);
    let missing = cmd.output().unwrap();
    assert_eq!(missing.status.code(), Some(2));
    let v = json(&missing);
    assert_eq!(v["schema"], "rust-anything/error@1");
    assert_eq!(v["error"]["code"], "result_not_kept", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("no kept result"),
        "{v}"
    );

    let help = run(&["result", "--help"], None);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("delivery.result_id"));
}

#[test]
fn cases_summarizes_a_recording_per_function() {
    let dir = std::env::temp_dir().join(format!("rust-anything-cases-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cases.jsonl"),
        concat!(
            "{\"fn\":\"f\",\"args\":[\"a\",1],\"ok\":2}\n",
            "{\"fn\":\"f\",\"args\":[{\"$utf16\":[55357]},1],\"error\":\"boom\"}\n",
        ),
    )
    .unwrap();
    let out = run(&["cases", "--json", "--stats"], Some(&dir));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["cases"], 2);
    let f = &v["functions"][0];
    assert_eq!(
        (f["name"].as_str(), f["threw"].as_u64()),
        (Some("f"), Some(1))
    );
    assert_eq!(
        v["stats"][0]["args"][0],
        serde_json::json!({"string": 1, "$utf16": 1})
    );
    let text = run(&["cases"], Some(&dir));
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("f: 2 cases, 1 threw (50%)"), "{text}");
    let text = run(&["cases", "--stats"], Some(&dir));
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("args[0]: $utf16 1, string 1"), "{text}");
    assert_eq!(f["sources"], serde_json::json!({"unknown": 2}));
    let out = run(&["cases", "--minimize", "--json"], Some(&dir));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["schema"], "rust-anything/minimize@1");
    assert_eq!(
        (v["cases"].as_u64(), v["written"].as_bool()),
        (Some(2), Some(false))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn analyze_json_warns_about_a_ported_function_that_logs_or_warns() {
    let repo =
        std::env::temp_dir().join(format!("rust-anything-json-logging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(repo.join("py/pkg")).unwrap();
    std::fs::create_dir_all(repo.join("ts/src")).unwrap();
    std::fs::write(
        repo.join("py/pkg/conf.py"),
        "import logging\nimport os\nimport warnings\n\n\
         logger = logging.getLogger(__name__)\n\n\n\
         def parse_config(text: str) -> dict:\n    logging.info('parsing %s', text)\n    return {'k': text}\n\n\n\
         def via_logger(n: int) -> int:\n    logger.debug('n=%d', n)\n    return n * 2\n\n\n\
         def deprecated(n: int) -> int:\n    warnings.warn('old', DeprecationWarning)\n    return n - 1\n\n\n\
         def logs_and_reads_env(n: int) -> str:\n    logger.info('n')\n    return os.environ['HOME']\n\n\n\
         def plain(n: int) -> int:\n    return n\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("ts/package.json"),
        r#"{"name":"warns","version":"1.0.0","type":"module"}"#,
    )
    .unwrap();
    std::fs::write(
        repo.join("ts/src/sum.ts"),
        "export function deprecatedSum(a: number, b: number): number {\n  \
         process.emitWarning('deprecatedSum is deprecated', 'DeprecationWarning');\n  return a + b;\n}\n\n\
         export function plain(n: number): number {\n  return n;\n}\n",
    )
    .unwrap();
    let notes = |dir: &str| -> Vec<String> {
        let out = run(&["analyze", "--json"], Some(&repo.join(dir)));
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json(&out)["units"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|u| u["notes"].as_array().unwrap().clone())
            .map(|n| n.as_str().unwrap().to_string())
            .collect()
    };
    let py = notes("py");
    let about = |notes: &[String], name: &str| -> Vec<String> {
        notes
            .iter()
            .filter(|n| n.starts_with(&format!("`{name}` ")))
            .cloned()
            .collect()
    };
    for name in ["parse_config", "via_logger"] {
        assert_eq!(
            about(&py, name),
            [format!(
                "`{name}` logs through `logging`: the port's log lines won't reach Python's \
                 logging handlers unless you forward them."
            )],
            "{py:?}"
        );
    }
    let deprecated = about(&py, "deprecated");
    assert_eq!(deprecated.len(), 1, "{py:?}");
    assert!(deprecated[0].contains("`warnings.warn`") && deprecated[0].contains("`-W error`"));
    assert!(about(&py, "logs_and_reads_env").is_empty(), "{py:?}");
    assert!(about(&py, "plain").is_empty(), "{py:?}");

    let ts = notes("ts");
    let sum = about(&ts, "deprecatedSum");
    assert_eq!(sum.len(), 1, "{ts:?}");
    assert!(sum[0].contains("`process.emitWarning`") && sum[0].contains("`--throw-deprecation`"));
    assert!(about(&ts, "plain").is_empty(), "{ts:?}");

    let text = run(&["analyze"], Some(&repo.join("py")));
    assert!(
        String::from_utf8_lossy(&text.stdout)
            .contains("- `parse_config` logs through `logging`: the port's log lines"),
        "{}",
        String::from_utf8_lossy(&text.stdout)
    );

    let py_root = repo.join("py");
    let outcome = bridge::bridge(&bridge::Options {
        root: &py_root,
        unit: "pkg/conf.py",
        kind: None,
        out: Some(repo.join("py-rs")),
        name: None,
        force: false,
        keep: Vec::new(),
        lang: None,
        batch: Vec::new(),
        as_json: Vec::new(),
        allocator: Default::default(),
    })
    .unwrap();
    assert!(
        outcome.exports.iter().any(|e| e == "via_logger"),
        "{:?}",
        outcome.exports
    );
    assert!(
        !outcome.exports.iter().any(|e| e == "logs_and_reads_env"),
        "{:?}",
        outcome.exports
    );
    assert_eq!(
        about(&outcome.notes, "via_logger").len(),
        1,
        "{:?}",
        outcome.notes
    );
    assert!(
        about(&outcome.notes, "plain").is_empty(),
        "{:?}",
        outcome.notes
    );
    let _ = std::fs::remove_dir_all(&repo);
}
