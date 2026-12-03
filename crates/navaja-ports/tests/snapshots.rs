//! insta snapshots of `explain` and `render::why_text` over every fixture
//! `cargo xtask capture-ports` wrote under `tests/fixtures/captured/`
//! (roadmap M4 item 5). The fixtures were captured on Windows, Linux and
//! macOS; every one is checked on every OS, since both steps are pure.
//!
//! Each fixture `<name>.json` has three snapshots in `tests/snapshots/`:
//! `explain@<name>.snap` (the explanation as JSON),
//! `why@<name>.snap` (the text, with the prefix `pd`) and
//! `plan@<name>.snap` (`plan_kill`'s plan as JSON, for the account that
//! captured the fixture: [`viewer`]).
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
use navaja_ports::kill::{NavajaProcess, plan_kill};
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

/// Navaja as the account that captured `name`: the runners' users (uid 1001
/// on ubuntu-24.04, 501 on macos-26), root for a fixture captured as root,
/// and no uid on Windows. Its PID is in no fixture.
fn viewer(name: &str) -> NavajaProcess {
    let uid = if name.contains("-as-root") {
        Some(0)
    } else if name.starts_with("linux-") {
        Some(1001)
    } else if name.starts_with("macos-") {
        Some(501)
    } else {
        None
    };
    NavajaProcess {
        pid: u32::MAX - 1,
        uid,
    }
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
fn explain_why_text_and_plan_match_their_snapshots() {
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
            insta::assert_json_snapshot!("plan", plan_kill(&facts, &viewer(&name)));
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

#[test]
fn plans_name_each_respawner_s4_3_captured_and_never_target_an_ancestor() {
    use navaja_ports::kill::{Refusal, SupervisorKind};
    use navaja_ports::{Field, ProcessRow};

    // Spike S4.3a's rows: (row, kind, [Linux, macOS, Windows] supervisor
    // PID, whether the supervisor holds the socket). dotnet watch's
    // supervisor is the process running dotnet-watch.dll; the `dotnet run`
    // it starts is restarted by it.
    let rows = [
        (
            "nodemon",
            SupervisorKind::Nodemon,
            [3828, 3677, 7472],
            false,
        ),
        (
            "node-watch",
            SupervisorKind::NodeWatch,
            [3895, 3870, 7912],
            false,
        ),
        (
            "dotnet-watch",
            SupervisorKind::DotnetWatch,
            [3970, 3950, 8288],
            false,
        ),
        (
            "watchexec",
            SupervisorKind::Watchexec,
            [4140, 4068, 8768],
            false,
        ),
        ("uvicorn", SupervisorKind::Uvicorn, [4201, 4127, 9532], true),
        ("pm2", SupervisorKind::Pm2, [4266, 4339, 8980], false),
        ("pm2-cluster", SupervisorKind::Pm2, [4266, 4339, 8980], true),
    ];
    let fixtures = fixtures();
    let mut checked = 0;
    for (row, kind, supervisor_pids, holds) in rows {
        for (os, supervisor) in ["linux", "macos", "windows"]
            .into_iter()
            .zip(supervisor_pids)
        {
            let suffix = format!("-s4-3-{row}-keep-args");
            let (name, facts) = fixtures
                .iter()
                .find(|(n, _)| n.starts_with(&format!("{os}-")) && n.ends_with(&suffix))
                .unwrap_or_else(|| panic!("no {os} fixture for {row}"));
            let plan = plan_kill(facts, &viewer(name));
            let found: Vec<_> = plan
                .supervisors
                .iter()
                .map(|s| (s.kind, s.pid, s.holds))
                .collect();
            assert_eq!(found, [(kind, supervisor, holds)], "{name}");
            // pm2's cluster daemon runs every pm2 app: refused, for pm2 stop.
            if row == "pm2-cluster" {
                assert_eq!(
                    plan.refusals,
                    [Refusal::Pm2Daemon { pid: supervisor }],
                    "{name}"
                );
                assert!(plan.targets.is_empty(), "{name}");
                checked += 1;
                continue;
            }
            assert!(!plan.is_refused(), "{name}: {:?}", plan.refusals);
            // R is the explanation's holder, and nothing above it is planned.
            let holder = explain(facts).holder.unwrap().pid;
            let root = plan.root.unwrap();
            assert_eq!(holder, Field::Value(root.pid), "{name}");
            let ancestors = navaja_ports::gather::chain(&facts.table, root.pid);
            for target in &plan.targets {
                assert!(
                    !ancestors[1..].contains(&target.id.pid),
                    "{name}: ancestor {} planned",
                    target.id.pid
                );
            }
            assert_eq!(
                facts.table.get(root.pid).and_then(ProcessRow::id),
                Some(root),
                "{name}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 21);

    // Its systemd rows head their units, so the unit is the fix.
    for row in ["systemd", "systemd-user"] {
        let (name, facts) = fixtures
            .iter()
            .find(|(n, _)| n.ends_with(&format!("-s4-3-{row}-keep-args")))
            .unwrap();
        let plan = plan_kill(facts, &viewer(name));
        assert!(
            matches!(plan.refusals.as_slice(), [Refusal::SystemdUnit { .. }]),
            "{name}: {:?}",
            plan.refusals
        );
        assert!(plan.supervisors.is_empty(), "{name}");
    }
}
