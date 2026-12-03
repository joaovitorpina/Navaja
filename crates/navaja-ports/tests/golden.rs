//! Golden tests for `explain` and `render::why_text` (roadmap M4 item 5).
//!
//! Each folder under `tests/golden/` holds hand-written `Facts`
//! (`facts.json`) and the text `why_text` must return for them with the
//! prefix `pd` (`why.txt`). `brief-why-5000` is BRIEF.md's first target
//! output, checked against BRIEF.md itself.
//!
//! After a deliberate change to the text, rewrite every `why.txt` with
//! `NAVAJA_BLESS=1 cargo test -p navaja-ports --test golden` and review the
//! diff.

use std::fs;
use std::path::{Path, PathBuf};

use navaja_ports::Facts;
use navaja_ports::explain::explain;
use navaja_ports::render::why_text;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn facts(case: &str) -> Facts {
    let path = golden_dir().join(case).join("facts.json");
    let json = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&json).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn why(case: &str) -> String {
    why_text(&explain(&facts(case)), "pd")
}

/// The code block under "Target output for `pd why 5000`:" in BRIEF.md,
/// its last newline included.
fn brief_target() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../BRIEF.md");
    let brief = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let after = brief
        .split_once("Target output for `pd why 5000`:")
        .expect("BRIEF.md names its `pd why 5000` target")
        .1;
    let block = after
        .split_once("```\n")
        .expect("a code block follows the heading")
        .1;
    block
        .split_once("```")
        .expect("the code block is closed")
        .0
        .to_owned()
}

#[test]
fn every_golden_matches_its_text() {
    let bless = std::env::var_os("NAVAJA_BLESS").is_some();
    let mut cases: Vec<PathBuf> = fs::read_dir(golden_dir())
        .expect("tests/golden exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.join("facts.json").is_file())
        .collect();
    cases.sort();
    assert!(
        cases.len() >= 2,
        "expected the golden cases, found {cases:?}"
    );

    let mut failed = Vec::new();
    for dir in &cases {
        let case = dir.file_name().unwrap().to_string_lossy().into_owned();
        let got = why(&case);
        let path = dir.join("why.txt");
        if bless {
            fs::write(&path, &got).expect("write why.txt");
            continue;
        }
        let want = fs::read_to_string(&path).unwrap_or_default();
        if got != want {
            failed.push(format!("--- {case}: want\n{want}--- {case}: got\n{got}"));
        }
    }
    assert!(
        failed.is_empty(),
        "golden text differs:\n{}",
        failed.join("\n")
    );
}

#[test]
fn the_brief_example_matches_brief_md_byte_for_byte() {
    let want = brief_target();
    assert!(want.ends_with("To free it:  pd kill 5000\n"), "{want:?}");
    assert!(want.contains("\n\nTo free it:"), "the blank line: {want:?}");
    assert_eq!(why("brief-why-5000"), want);
    // The committed golden is the brief's text too, so a change to either
    // shows up as a diff. (Skipped while blessing, which rewrites it.)
    if std::env::var_os("NAVAJA_BLESS").is_some() {
        return;
    }
    let golden = fs::read_to_string(golden_dir().join("brief-why-5000/why.txt")).unwrap();
    assert_eq!(golden, want);
}

#[test]
fn an_unavailable_working_directory_and_command_show_their_reasons() {
    let text = why("cwd-and-command-unavailable");
    assert!(
        text.contains("\n  started from  unavailable (needs root)\n"),
        "{text}"
    );
    assert!(
        text.contains("\n  command       unavailable (needs root)\n"),
        "{text}"
    );
    for line in text.lines().filter(|l| l.starts_with("  ")) {
        let value = line.get(16..).unwrap_or("");
        assert!(!value.trim().is_empty(), "empty value in {line:?}");
    }
    for line in text.lines() {
        assert_eq!(line, line.trim_end(), "trailing space in {line:?}");
    }
}

#[test]
fn no_golden_line_has_an_empty_value() {
    for entry in fs::read_dir(golden_dir()).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("facts.json").is_file() {
            continue;
        }
        let case = dir.file_name().unwrap().to_string_lossy().into_owned();
        let text = why(&case);
        for line in text.lines().filter(|l| l.starts_with("  ")) {
            let value = line.get(16..).unwrap_or("");
            assert!(!value.trim().is_empty(), "{case}: empty value in {line:?}");
        }
    }
}
