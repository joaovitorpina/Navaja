use std::cell::Cell;
use std::net::{IpAddr, Ipv4Addr};

use super::*;
use crate::gather::gather;
use crate::kill::Role;
use crate::model::{Facts, ProcessInfo, ProcessRow, ProcessTable, Reason};
use crate::testing::FakePlatform;
use crate::{Family, Socket};

const NOW: i64 = 1_764_763_200_000;
const NAVAJA: NavajaProcess = NavajaProcess {
    pid: 9_000,
    uid: Some(1000),
};

/// Time that passes only when a wait sleeps.
#[derive(Default)]
struct FakeClock(Cell<Duration>);

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.0.get()
    }

    fn sleep(&self, d: Duration) {
        self.0.set(self.0.get() + d);
    }
}

fn socket(pid: u32) -> Socket {
    Socket {
        proto: Proto::Tcp,
        family: Family::V4,
        local_addr: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        local_port: 8000,
        pid: Field::Value(pid),
        uid: Field::Value(1000),
        created_ms: Field::Unavailable(Reason::NotSupported),
        pid_reused: Field::Unavailable(Reason::NotSupported),
    }
}

fn row(pid: u32, ppid: Option<u32>, started_ago_s: i64, image: &str) -> ProcessRow {
    ProcessRow {
        pid,
        ppid,
        started_ms: Field::Value(NOW - started_ago_s * 1000),
        image: Field::Value(image.into()),
    }
}

fn info(pid: u32, name: &str) -> ProcessInfo {
    ProcessInfo {
        pid,
        started_ms: Field::Value(NOW - 60_000),
        name: Field::Value(name.into()),
        exe: Field::Value(format!("/usr/bin/{name}")),
        cmdline: Field::Value(vec![name.to_owned()]),
        user: Field::Value("dev".into()),
        cwd: Some(Field::Value("/home/dev/app".into())),
    }
}

/// A terminal (100) > node server (300) on port 8000, with a worker (400)
/// and the worker's child (500).
fn server_tree() -> Facts {
    Facts {
        port: 8000,
        proto: Proto::Tcp,
        now_ms: NOW,
        sockets: vec![socket(300)],
        table: ProcessTable {
            taken_ms: NOW - 10,
            rows: vec![
                row(1, None, 9000, "/sbin/init"),
                row(100, Some(1), 3600, "/usr/bin/bash"),
                row(300, Some(100), 60, "/usr/bin/node"),
                row(400, Some(300), 50, "/usr/bin/node"),
                row(500, Some(400), 40, "/usr/bin/esbuild"),
            ],
        },
        processes: vec![info(300, "node"), info(100, "bash"), info(1, "systemd")],
        findings: Vec::new(),
    }
}

/// The plan the user confirmed: from `facts`, gathered as the app would.
fn confirmed(facts: &Facts) -> KillPlan {
    let platform = FakePlatform::from_facts(facts);
    let plan = plan_kill(&gather(&platform, 8000, Proto::Tcp).unwrap(), &NAVAJA);
    assert!(!plan.is_refused(), "{:?}", plan.refusals);
    plan
}

fn id(facts: &Facts, pid: u32) -> ProcId {
    facts.table.get(pid).and_then(ProcessRow::id).unwrap()
}

fn run(platform: &FakePlatform, plan: &KillPlan, e: Escalation) -> Result<KillReport, KillDenied> {
    kill_with(platform, plan, &NAVAJA, e, &FakeClock::default())
}

fn sent(platform: &FakePlatform) -> Vec<(u32, Signal)> {
    platform
        .sent()
        .iter()
        .map(|s| (s.target.pid, s.signal))
        .collect()
}

#[test]
fn a_new_process_in_the_tree_makes_the_plan_stale_and_nothing_is_signalled() {
    let f = server_tree();
    let plan = confirmed(&f);
    let mut now = f.clone();
    now.table.rows.push(row(600, Some(400), 1, "/usr/bin/node"));
    let platform = FakePlatform::from_facts(&now);

    let Err(KillDenied::Stale { fresh }) = run(&platform, &plan, Escalation::UNIX) else {
        panic!("not stale");
    };
    assert!(fresh.targets.iter().any(|t| t.id.pid == 600), "{fresh:#?}");
    assert!(platform.sent().is_empty());
}

#[test]
fn a_changed_start_time_makes_the_plan_stale_and_nothing_is_signalled() {
    let f = server_tree();
    let plan = confirmed(&f);
    // 400 exited and a new process was given its PID, under the same parent.
    let mut now = f.clone();
    now.table.rows[3] = row(400, Some(300), 2, "/usr/bin/node");
    let platform = FakePlatform::from_facts(&now);

    assert!(matches!(
        run(&platform, &plan, Escalation::UNIX),
        Err(KillDenied::Stale { .. })
    ));
    assert!(platform.sent().is_empty());
}

#[test]
fn a_process_that_left_the_tree_makes_the_plan_stale() {
    let f = server_tree();
    let plan = confirmed(&f);
    let mut now = f.clone();
    now.table.rows.retain(|r| r.pid != 500);
    let platform = FakePlatform::from_facts(&now);
    assert!(matches!(
        run(&platform, &plan, Escalation::UNIX),
        Err(KillDenied::Stale { .. })
    ));
    assert!(platform.sent().is_empty());
}

#[test]
fn a_port_no_longer_held_makes_the_plan_stale() {
    let f = server_tree();
    let plan = confirmed(&f);
    let mut now = f.clone();
    now.sockets.clear();
    let platform = FakePlatform::from_facts(&now);
    let Err(KillDenied::Stale { fresh }) = run(&platform, &plan, Escalation::UNIX) else {
        panic!("not stale");
    };
    assert!(fresh.is_refused());
    assert!(platform.sent().is_empty());
}

#[test]
fn a_later_snapshot_time_alone_is_not_a_difference() {
    let f = server_tree();
    let mut plan = confirmed(&f);
    plan.taken_ms -= 60_000;
    let platform = FakePlatform::from_facts(&f);
    assert!(run(&platform, &plan, Escalation::UNIX).is_ok());
}

#[test]
fn a_refused_plan_is_not_carried_out() {
    let f = server_tree();
    let plan = plan_kill(
        &f,
        &NavajaProcess {
            pid: 100,
            uid: Some(1000),
        },
    );
    assert!(plan.is_refused());
    let platform = FakePlatform::from_facts(&f);
    assert_eq!(
        run(&platform, &plan, Escalation::UNIX),
        Err(KillDenied::Refused)
    );
    assert!(platform.sent().is_empty());
    assert_eq!(
        platform
            .table_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}

#[test]
fn a_failed_snapshot_signals_nothing() {
    let f = server_tree();
    let plan = confirmed(&f);
    let platform = FakePlatform {
        table_error: Some(PortsError::new(Reason::QueryFailed)),
        ..FakePlatform::from_facts(&f)
    };
    assert_eq!(
        run(&platform, &plan, Escalation::UNIX),
        Err(KillDenied::Snapshot {
            error: PortsError::new(Reason::QueryFailed)
        })
    );
    assert!(platform.sent().is_empty());
}

#[test]
fn unix_sends_sigterm_deepest_first_and_reports_the_port_free() {
    let f = server_tree();
    let plan = confirmed(&f);
    let platform = FakePlatform::from_facts(&f);
    let clock = FakeClock::default();

    let report = kill_with(&platform, &plan, &NAVAJA, Escalation::UNIX, &clock).unwrap();
    assert_eq!(
        sent(&platform),
        [
            (500, Signal::Term),
            (400, Signal::Term),
            (300, Signal::Term)
        ]
    );
    assert_eq!(
        report.killed,
        [500, 400, 300].map(|pid| Signalled {
            target: id(&f, pid),
            signal: Signal::Term,
        })
    );
    assert!(report.gone.is_empty() && report.failed.is_empty() && report.survivors.is_empty());
    assert_eq!(report.port_free, Field::Value(true));
    assert!(report.held_by.is_empty());
    assert_eq!((report.port, report.proto), (8000, Proto::Tcp));
    assert_eq!(clock.now(), Duration::ZERO, "nothing was left to wait for");
}

#[test]
fn a_process_that_ignores_sigterm_gets_sigkill_3_s_later() {
    let f = server_tree();
    let plan = confirmed(&f);
    let platform = FakePlatform {
        ignores_term: vec![300],
        ..FakePlatform::from_facts(&f)
    };
    let clock = FakeClock::default();

    let report = kill_with(&platform, &plan, &NAVAJA, Escalation::UNIX, &clock).unwrap();
    assert_eq!(
        sent(&platform),
        [
            (500, Signal::Term),
            (400, Signal::Term),
            (300, Signal::Term),
            (300, Signal::Kill)
        ]
    );
    assert_eq!(clock.now(), Duration::from_secs(3));
    assert_eq!(
        report.killed.last(),
        Some(&Signalled {
            target: id(&f, 300),
            signal: Signal::Kill
        })
    );
    assert_eq!(report.port_free, Field::Value(true));
}

#[test]
fn windows_terminates_every_target_without_sigterm() {
    let f = server_tree();
    let plan = confirmed(&f);
    let platform = FakePlatform::from_facts(&f);
    let report = run(&platform, &plan, Escalation::WINDOWS).unwrap();
    assert_eq!(
        sent(&platform),
        [
            (500, Signal::Kill),
            (400, Signal::Kill),
            (300, Signal::Kill)
        ]
    );
    assert_eq!(report.killed.len(), 3);
    assert_eq!(report.port_free, Field::Value(true));
}

#[test]
fn a_process_whose_start_time_changed_after_the_replan_is_skipped_and_reported() {
    let f = server_tree();
    let plan = confirmed(&f);
    // The re-plan reads the table once and matches; then 400 exits and its
    // PID goes to a new process before its signal.
    let mut later = f.table.clone();
    later.rows[3] = row(400, Some(300), 0, "/usr/bin/node");
    let platform = FakePlatform {
        table_after: Some((1, later)),
        ..FakePlatform::from_facts(&f)
    };

    let report = run(&platform, &plan, Escalation::UNIX).unwrap();
    assert_eq!(sent(&platform), [(500, Signal::Term), (300, Signal::Term)]);
    assert_eq!(report.gone, [id(&f, 400)]);
    assert_eq!(
        report
            .killed
            .iter()
            .map(|s| s.target.pid)
            .collect::<Vec<_>>(),
        [500, 300]
    );
    assert!(report.survivors.is_empty() && report.failed.is_empty());
}

#[test]
fn a_process_no_signal_ends_is_a_survivor() {
    let f = server_tree();
    let plan = confirmed(&f);
    let platform = FakePlatform {
        unkillable: vec![300],
        ..FakePlatform::from_facts(&f)
    };
    let clock = FakeClock::default();
    let report = kill_with(&platform, &plan, &NAVAJA, Escalation::UNIX, &clock).unwrap();
    assert_eq!(report.survivors, [id(&f, 300)]);
    assert_eq!(
        sent(&platform).last(),
        Some(&(300, Signal::Kill)),
        "SIGKILL after SIGTERM"
    );
    // 3 s for SIGTERM, then the settle wait after SIGKILL.
    assert_eq!(clock.now(), Duration::from_secs(5));
    assert_eq!(report.port_free, Field::Value(false));
    assert_eq!(report.held_by, [Field::Value(300)]);
}

#[test]
fn a_signal_that_fails_is_reported_with_its_error() {
    let f = server_tree();
    let plan = confirmed(&f);
    let refused = KillError::Unavailable {
        reason: Reason::NeedsRoot,
    };
    let platform = FakePlatform {
        signal_errors: vec![(400, refused)],
        ..FakePlatform::from_facts(&f)
    };
    let report = run(&platform, &plan, Escalation::UNIX).unwrap();
    assert_eq!(
        report.failed,
        [Failure {
            target: id(&f, 400),
            signal: Signal::Term,
            error: refused,
        }]
    );
    assert_eq!(sent(&platform), [(500, Signal::Term), (300, Signal::Term)]);
    assert_eq!(report.killed.len(), 2);
}

#[test]
fn a_holder_the_plan_did_not_reach_keeps_the_port() {
    // Another holder, which R didn't launch, listens on the port too.
    let mut f = server_tree();
    f.sockets.push(socket(700));
    f.table.rows.push(row(700, Some(1), 30, "/usr/bin/python3"));
    f.processes.push(info(700, "python3"));
    let plan = confirmed(&f);
    assert_eq!(plan.outside, [Field::Value(700)]);
    assert_eq!(plan.targets.last().map(|t| t.role), Some(Role::Holder));
    let platform = FakePlatform::from_facts(&f);

    let report = run(&platform, &plan, Escalation::UNIX).unwrap();
    assert!(!sent(&platform).iter().any(|(pid, _)| *pid == 700));
    assert_eq!(report.port_free, Field::Value(false));
    assert_eq!(report.held_by, [Field::Value(700)]);
}

#[test]
fn a_socket_still_listed_for_a_killed_target_is_waited_out() {
    // Windows lists a socket for a moment after `TerminateProcess`.
    let f = server_tree();
    let plan = confirmed(&f);
    let platform = FakePlatform {
        lingering_reads: 3.into(),
        ..FakePlatform::from_facts(&f)
    };
    let clock = FakeClock::default();

    let report = kill_with(&platform, &plan, &NAVAJA, Escalation::WINDOWS, &clock).unwrap();
    assert_eq!(report.port_free, Field::Value(true));
    assert!(report.held_by.is_empty());
    assert_eq!(
        clock.now(),
        Duration::from_millis(150),
        "three rescans 50 ms apart"
    );
}

#[test]
fn a_socket_listed_for_a_killed_target_past_1_s_is_reported() {
    let f = server_tree();
    let plan = confirmed(&f);
    let platform = FakePlatform {
        lingering_reads: 1_000.into(),
        ..FakePlatform::from_facts(&f)
    };
    let clock = FakeClock::default();

    let report = kill_with(&platform, &plan, &NAVAJA, Escalation::WINDOWS, &clock).unwrap();
    assert_eq!(report.port_free, Field::Value(false));
    assert_eq!(report.held_by, [Field::Value(300)]);
    assert_eq!(clock.now(), Duration::from_secs(1));
}

#[test]
fn a_holder_the_plan_did_not_reach_is_not_waited_for() {
    let mut f = server_tree();
    f.sockets.push(socket(700));
    f.table.rows.push(row(700, Some(1), 30, "/usr/bin/python3"));
    f.processes.push(info(700, "python3"));
    let plan = confirmed(&f);
    let platform = FakePlatform::from_facts(&f);
    let clock = FakeClock::default();

    let report = kill_with(&platform, &plan, &NAVAJA, Escalation::UNIX, &clock).unwrap();
    assert_eq!(report.held_by, [Field::Value(700)]);
    assert_eq!(clock.now(), Duration::ZERO);
}

#[test]
fn stale_is_reported_as_ports_plan_stale() {
    assert_eq!(PLAN_STALE.as_str(), "ports.plan_stale");
    let denied = serde_json::to_value(KillDenied::Refused).unwrap();
    assert_eq!(denied, serde_json::json!({ "kind": "refused" }));
}

/// Over the platform of the OS the tests run on, with children this test
/// starts: nothing else is ever signalled.
mod native {
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    use super::*;
    use crate::explain::file_name;
    use crate::sys::native;

    /// A child that ends when told and is reaped on drop.
    struct Started(Child);

    impl Drop for Started {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts the children it signals"
    )]
    fn start(program: &str, args: &[&str]) -> Started {
        Started(
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap_or_else(|e| panic!("start {program}: {e}")),
        )
    }

    /// A child that sleeps for a minute.
    fn sleeper() -> Started {
        if cfg!(windows) {
            start("ping", &["-n", "60", "127.0.0.1"])
        } else {
            start("sleep", &["60"])
        }
    }

    /// The child's identity, once its image is `image` (after any `exec`).
    fn identity(child: &Started, image: &str) -> ProcId {
        let platform = native();
        let pid = child.0.id();
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let table = platform.process_table().expect("process table");
            if let Some(row) = table.get(pid)
                && let Field::Value(path) = &row.image
                // Windows keeps the image's own case: `PING.EXE`.
                && file_name(path)
                    .to_ascii_lowercase()
                    .trim_end_matches(".exe")
                    == image
                && let Some(id) = row.id()
            {
                return id;
            }
            assert!(Instant::now() < until, "{pid} never ran {image}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_child_is_stopped_through_platform_signal() {
        let mut child = sleeper();
        let id = identity(&child, if cfg!(windows) { "ping" } else { "sleep" });
        let platform = native();
        assert!(platform.running(id));

        let first = if cfg!(windows) {
            Signal::Kill
        } else {
            Signal::Term
        };
        assert_eq!(
            platform.signal(id, first),
            Ok(Signalled {
                target: id,
                signal: first
            })
        );
        let status = child.0.wait().expect("wait");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
        }
        #[cfg(windows)]
        assert_eq!(status.code(), Some(1), "{status:?}");

        assert!(!platform.running(id));
        assert_eq!(platform.signal(id, Signal::Kill), Err(KillError::Gone));
    }

    #[test]
    fn a_wrong_start_time_is_gone_and_gets_no_signal() {
        let mut child = sleeper();
        let id = identity(&child, if cfg!(windows) { "ping" } else { "sleep" });
        let platform = native();
        let other = ProcId {
            started_ms: id.started_ms - 1_000,
            ..id
        };
        assert!(!platform.running(other));
        assert_eq!(platform.signal(other, Signal::Kill), Err(KillError::Gone));
        assert_eq!(child.0.try_wait().expect("try_wait"), None, "still running");
        assert!(platform.running(id));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_ignores_sigterm_is_gone_after_sigkill_about_3_s_later() {
        // `exec` keeps the ignored SIGTERM: sleep itself ignores it.
        let child = start("sh", &["-c", "trap '' TERM; exec sleep 60"]);
        let id = identity(&child, "sleep");
        let platform = native();

        let started = Instant::now();
        let report = stop(&platform, &[id], Escalation::UNIX, &SystemClock::new());
        let took = started.elapsed();
        assert_eq!(
            report.killed,
            [Signalled {
                target: id,
                signal: Signal::Kill
            }],
            "{report:#?}"
        );
        assert!(report.survivors.is_empty());
        assert!(
            took >= Duration::from_secs(3) && took < Duration::from_secs(5),
            "{took:?}"
        );
        assert!(!platform.running(id));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_takes_sigterm_is_gone_without_sigkill() {
        let child = sleeper();
        let id = identity(&child, "sleep");
        let started = Instant::now();
        let report = stop(&native(), &[id], Escalation::UNIX, &SystemClock::new());
        assert_eq!(
            report.killed,
            [Signalled {
                target: id,
                signal: Signal::Term
            }]
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
