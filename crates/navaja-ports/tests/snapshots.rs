//! insta snapshots of `explain` and `render::why_text` over every fixture
//! `cargo xtask capture-ports` wrote under `tests/fixtures/captured/`
//! (roadmap M4 item 5). The fixtures were captured on Windows, Linux and
//! macOS; every one is checked on every OS, since both steps are pure.
//!
//! Each fixture `<name>.json` has two snapshots in `tests/snapshots/`:
//! `explain@<name>.snap` (the explanation as JSON) and
//! `why@<name>.snap` (the text, with the prefix `pd`).
//!
//! After capturing a new fixture, or a deliberate change to either step, run
//! `INSTA_UPDATE=always cargo nextest run -p navaja-ports --test snapshots`
//! (or `cargo insta test -p navaja-ports --test snapshots --review`) and
//! review the `.snap` diff. CI never writes snapshots: a missing or
//! different one fails.

use std::fs;
use std::path::{Path, PathBuf};

use navaja_ports::Facts;
use navaja_ports::explain::explain;
use navaja_ports::render::why_text;

fn captured_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/captured")
}

/// Every captured fixture, by file stem, sorted.
fn fixtures() -> Vec<(String, Facts)> {
    let mut paths: Vec<PathBuf> = fs::read_dir(captured_dir())
        .expect("tests/fixtures/captured exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let json =
                fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let facts =
                serde_json::from_str(&json).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            (name, facts)
        })
        .collect()
}

#[test]
fn every_os_has_captured_fixtures() {
    let names: Vec<String> = fixtures().into_iter().map(|(name, _)| name).collect();
    for os in ["windows", "linux", "macos"] {
        assert!(
            names.iter().any(|n| n.starts_with(&format!("{os}-"))),
            "no fixture captured on {os}: {names:?}"
        );
    }
}

#[test]
fn explain_and_why_text_match_their_snapshots() {
    for (name, facts) in fixtures() {
        let explanation = explain(&facts);
        insta::with_settings!({
            snapshot_suffix => name.as_str(),
            description => format!("tests/fixtures/captured/{name}.json"),
            omit_expression => true,
            prepend_module_to_snapshot => false,
        }, {
            insta::assert_json_snapshot!("explain", explanation);
            insta::assert_snapshot!("why", why_text(&explanation, "pd"));
        });
    }
}

#[test]
fn no_captured_fixture_keeps_an_argument() {
    // capture-ports redacts arguments unless told not to; a fixture captured
    // with --keep-args must say so in its name.
    for (name, facts) in fixtures() {
        if name.ends_with("-keep-args") {
            continue;
        }
        for process in &facts.processes {
            if let Some(cmdline) = process.cmdline.value() {
                for arg in cmdline.iter().skip(1) {
                    assert_eq!(arg, "<redacted>", "{name}: pid {}", process.pid);
                }
            }
        }
    }
}
