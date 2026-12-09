//! `known-failures.txt`: a port under way passes `gate` on the cases it lists as failing, a listed
//! case that starts passing fails the gate until its line goes, and every gate adds its counts to
//! `.rust-anything/progress.jsonl`. Builds a real napi port (`node` and cargo).

mod common;

use std::path::{Path, PathBuf};

use rust_anything::bridge::{self, Kind};
use rust_anything::gate::{GateOptions, GateOutcome};
use rust_anything::harness::{self, DiffOptions, RecordOptions};
use rust_anything::known_failures::{self, Update};

fn bridged(name: &str, source: &str, port: &str) -> (PathBuf, PathBuf) {
    let repo = std::env::temp_dir().join(format!("rust-anything-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(
        repo.join("package.json"),
        format!(r#"{{ "name": "{name}", "private": true, "type": "module" }}"#),
    )
    .unwrap();
    std::fs::write(repo.join("src/calc.ts"), source).unwrap();
    let dir = repo.join("rust/unit");
    bridge::bridge(&bridge::Options {
        root: &repo,
        unit: "src/calc.ts",
        kind: Some(Kind::Napi),
        out: Some(dir.clone()),
        name: Some(format!("{name}-rs")),
        force: false,
        keep: Vec::new(),
        lang: None,
        batch: Vec::new(),
        as_json: Vec::new(),
        allocator: Default::default(),
    })
    .unwrap();
    std::fs::write(dir.join("src/port.rs"), port).unwrap();
    bridge::refresh(&dir).unwrap();
    (repo, dir)
}

fn check<'a>(g: &'a GateOutcome, name: &str) -> Option<&'a rust_anything::gate::Check> {
    g.checks.iter().find(|c| c.name == name)
}

fn diff(dir: &Path, update: Update) -> (harness::DiffOutcome, known_failures::Progress) {
    let (d, p, _) = known_failures::diff_updating(
        &DiffOptions {
            crate_dir: dir,
            module: None,
            ignore_key_order: false,
            float_tolerance: None,
            node_args: &[],
        },
        update,
        &[],
    )
    .unwrap();
    (d, p)
}

#[test]
fn known_failures_let_a_port_pass_on_what_is_done_and_ratchet_when_it_improves() {
    if !common::have("node") {
        return;
    }
    let (repo, dir) = bridged(
        "known-failures",
        "export function sum3(a: number, b: number, c: number): number {\n  return a + b + c\n}\n",
        "pub fn sum3(a: f64, b: f64, c: f64) -> Result<f64, String> {\n    if a < 0.0 {\n        return Ok(0.0);\n    }\n    Ok(a + b + c)\n}\n",
    );
    harness::record(&RecordOptions {
        crate_dir: &dir,
        count: 20,
        inputs: None,
        module: None,
        resolve_from: None,
        node_args: &[],
        sandbox: false,
    })
    .unwrap();
    harness::build(&dir).unwrap();
    let gate = |held_out_cases: usize| {
        rust_anything::gate::gate_with(
            &dir,
            &[],
            &GateOptions {
                held_out_cases,
                ..GateOptions::default()
            },
        )
        .unwrap()
    };

    // Without a list the port fails as before.
    let (before, p) = diff(&dir, Update::Read);
    assert!(before.failed > 0, "a negative first argument must fail");
    assert_eq!((p.known_failing, p.listed), (0, 0));
    assert!(!gate(0).passed);

    // Listing the failures turns them into known failures.
    let (written, p) = diff(&dir, Update::Write);
    assert_eq!(written.failed, 0);
    assert_eq!(p.known_failing, before.failed);
    assert!(p.listed > 0 && p.listed <= before.failed);
    assert!(
        written
            .mismatches
            .iter()
            .all(|m| m["known_failure"] == true)
    );
    let g = gate(5);
    assert!(g.passed, "{}", rust_anything::gate::text(&g));
    let held_out = check(&g, "held-out").unwrap();
    assert!(held_out.detail.starts_with("skipped: "), "{held_out:?}");
    assert!(check(&g, "known failures").unwrap().passed);
    let p = g.progress.clone().unwrap();
    assert_eq!(
        (p.passing + p.known_failing + p.failing, p.failing),
        (p.total, 0)
    );
    let text = rust_anything::gate::text(&g);
    assert!(
        text.contains("known failures in known-failures.txt"),
        "{text}"
    );
    assert!(text.contains("\nprogress: passing "), "{text}");

    // The port is fixed: every listed case now passes, and the gate says which lines to delete.
    std::fs::write(
        dir.join("src/port.rs"),
        "pub fn sum3(a: f64, b: f64, c: f64) -> Result<f64, String> {\n    Ok(a + b + c)\n}\n",
    )
    .unwrap();
    harness::build(&dir).unwrap();
    let g = gate(0);
    assert!(!g.passed);
    let c = check(&g, "known failures").unwrap();
    assert!(
        !c.passed && c.detail.contains("no longer fails") && c.detail.contains("delete this line"),
        "{c:?}"
    );
    assert!(c.detail.starts_with("known-failures.txt:"), "{c:?}");

    // Pruning deletes those lines, and the gate passes with no known failures left.
    let (_, p) = diff(&dir, Update::Prune);
    assert_eq!((p.listed, p.known_failing), (0, 0));
    assert!(known_failures::read(&dir).unwrap().is_empty());
    let g = gate(0);
    assert!(g.passed, "{}", rust_anything::gate::text(&g));
    assert!(check(&g, "known failures").is_none());

    // Each gate added its counts to the history.
    let runs = known_failures::history(&dir);
    assert_eq!(runs.len(), 4, "{runs:?}");
    assert!(!runs[0].passed && runs[0].failing > 0);
    assert!(runs[1].passed && runs[1].known_failing > 0);
    assert_eq!(runs[3].passing, runs[3].total);
    let shown = known_failures::history_text(&known_failures::history_report(&dir));
    assert!(shown.contains("4 gate runs"), "{shown}");
    std::fs::remove_dir_all(repo).unwrap();
}
