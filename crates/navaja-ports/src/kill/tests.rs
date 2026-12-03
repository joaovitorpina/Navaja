use std::net::{IpAddr, Ipv4Addr};

use super::*;
use crate::gather::gather;
use crate::testing::FakePlatform;
use crate::{Family, Finding, ProcessTable, Socket, UnitScope};

const NOW: i64 = 1_764_763_200_000;
const V4_ANY: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
/// Navaja, in these facts: no table row unless a test adds one.
const NAVAJA: NavajaProcess = NavajaProcess {
    pid: 9_000,
    uid: Some(1000),
};

fn socket(pid: u32) -> Socket {
    Socket {
        proto: Proto::Tcp,
        family: Family::V4,
        local_addr: V4_ANY,
        local_port: 8000,
        pid: Field::Value(pid),
        uid: Field::Value(1000),
        created_ms: Field::Unavailable(Reason::NotSupported),
        pid_reused: Field::Unavailable(Reason::NotSupported),
    }
}

/// A Windows socket: no uid, a creation time, and owner verification.
fn win_socket(pid: u32, created_ago_s: i64, reused: bool) -> Socket {
    Socket {
        uid: Field::Unavailable(Reason::NotSupported),
        created_ms: Field::Value(NOW - created_ago_s * 1000),
        pid_reused: Field::Value(reused),
        ..socket(pid)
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

fn info(pid: u32, name: &str, args: &[&str]) -> ProcessInfo {
    ProcessInfo {
        pid,
        started_ms: Field::Value(NOW - 60_000),
        name: Field::Value(name.into()),
        exe: Field::Value(format!("/usr/bin/{name}")),
        cmdline: Field::Value(args.iter().map(|a| (*a).to_owned()).collect()),
        user: Field::Value("dev".into()),
        cwd: Some(Field::Value("/home/dev/app".into())),
    }
}

fn facts(sockets: Vec<Socket>, rows: Vec<ProcessRow>, processes: Vec<ProcessInfo>) -> Facts {
    Facts {
        port: 8000,
        proto: Proto::Tcp,
        now_ms: NOW,
        sockets,
        table: ProcessTable {
            taken_ms: NOW - 10,
            rows,
        },
        processes,
        findings: Vec::new(),
    }
}

/// A terminal (100) > nodemon (200) > node server (300) tree, with the
/// server on the port and two processes below it: a worker (400) and the
/// worker's child (500).
fn nodemon_tree() -> Facts {
    facts(
        vec![socket(300)],
        vec![
            row(1, None, 9000, "/sbin/init"),
            row(100, Some(1), 3600, "/usr/bin/bash"),
            row(200, Some(100), 600, "/usr/bin/node"),
            row(300, Some(200), 60, "/usr/bin/node"),
            row(400, Some(300), 50, "/usr/bin/node"),
            row(500, Some(400), 40, "/usr/bin/esbuild"),
        ],
        vec![
            info(300, "node", &["node", "server.js"]),
            info(
                200,
                "node",
                &[
                    "node",
                    "/app/node_modules/nodemon/bin/nodemon.js",
                    "--watch",
                    "src",
                    "server.js",
                ],
            ),
            info(100, "bash", &["bash"]),
            info(1, "systemd", &["/sbin/init"]),
        ],
    )
}

fn pids(plan: &KillPlan) -> Vec<u32> {
    plan.targets.iter().map(|t| t.id.pid).collect()
}

fn id(facts: &Facts, pid: u32) -> ProcId {
    facts.table.get(pid).and_then(ProcessRow::id).unwrap()
}

/// Facts where `pid` holds the port with image `image`, under a shell.
fn holder_named(pid: u32, image: &str) -> Facts {
    facts(
        vec![socket(pid)],
        vec![
            row(100, None, 3600, "/usr/bin/bash"),
            row(pid, Some(100), 60, image),
        ],
        Vec::new(),
    )
}

#[test]
fn the_plan_holds_the_server_and_its_children_but_not_nodemon_or_the_terminal() {
    let f = nodemon_tree();
    let plan = plan_kill(&f, &NAVAJA);
    assert!(!plan.is_refused(), "{:?}", plan.refusals);
    assert_eq!(plan.root, Some(id(&f, 300)));
    assert_eq!(pids(&plan), [500, 400, 300]);
    assert!(!pids(&plan).contains(&200), "nodemon is an ancestor");
    assert!(!pids(&plan).contains(&100), "the terminal is an ancestor");
    assert_eq!(
        plan.targets.iter().map(|t| t.role).collect::<Vec<_>>(),
        [Role::Descendant, Role::Descendant, Role::Holder]
    );
    assert_eq!(plan.targets[2].parent, None);
    assert_eq!(plan.targets[0].parent, Some(400));
    assert_eq!(
        plan.supervisors,
        [Supervisor {
            pid: 200,
            name: Field::Value("node".into()),
            kind: SupervisorKind::Nodemon,
            holds: false,
        }]
    );
    assert!(plan.outside.is_empty());
    assert!(plan.left_out.is_empty());
}

#[test]
fn descendants_come_before_their_parents() {
    // A wider tree: R (300) has two children, one with two levels below it,
    // started in an order unrelated to depth.
    let mut f = nodemon_tree();
    f.table.rows.extend([
        row(410, Some(300), 5, "/usr/bin/node"),
        row(510, Some(410), 3, "/usr/bin/sh"),
        row(610, Some(510), 1, "/usr/bin/sleep"),
        row(520, Some(400), 45, "/usr/bin/sh"),
    ]);
    let plan = plan_kill(&f, &NAVAJA);
    let order = pids(&plan);
    for target in &plan.targets {
        if let Some(parent) = target.parent {
            let child_at = order.iter().position(|&p| p == target.id.pid).unwrap();
            let parent_at = order.iter().position(|&p| p == parent).unwrap();
            assert!(
                child_at < parent_at,
                "{order:?}: {} after {parent}",
                target.id.pid
            );
        }
    }
    assert_eq!(order.last(), Some(&300));
    assert_eq!(order.len(), 7);
    // The deepest first.
    assert_eq!(order[0], 610);
}

#[test]
fn plan_kill_signals_nothing() {
    // It takes the facts and Navaja's identity, no Platform: gathering is
    // the only step that touches the OS, and its fake records any signal.
    let f = nodemon_tree();
    let platform = FakePlatform::from_facts(&f);
    let gathered = gather(&platform, 8000, Proto::Tcp).unwrap();
    let plan = plan_kill(&gathered, &NAVAJA);
    assert_eq!(pids(&plan), [500, 400, 300]);
    assert!(platform.sent().is_empty());
    // And it is pure: the same facts give the same plan.
    assert_eq!(plan_kill(&gathered.clone(), &NAVAJA), plan);
}

#[test]
fn a_stale_ppid_is_refused_its_place_in_the_plan() {
    // 450 lists R (300) as its parent but started before it: its parent
    // was an earlier process whose PID 300 has since been reused.
    let mut f = nodemon_tree();
    f.table.rows.push(row(450, Some(300), 120, "/usr/bin/vim"));
    let plan = plan_kill(&f, &NAVAJA);
    assert!(!plan.is_refused());
    assert!(!pids(&plan).contains(&450));
    assert_eq!(
        plan.left_out,
        [LeftOut {
            pid: 450,
            end: ChainEnd::ParentGone { ppid: 300 },
        }]
    );
}

#[test]
fn a_child_whose_start_time_is_unavailable_is_left_out() {
    let mut f = nodemon_tree();
    f.table.rows.push(ProcessRow {
        pid: 460,
        ppid: Some(300),
        started_ms: Field::Unavailable(Reason::NeedsElevation),
        image: Field::Unavailable(Reason::NeedsElevation),
    });
    let plan = plan_kill(&f, &NAVAJA);
    assert!(!pids(&plan).contains(&460));
    assert_eq!(
        plan.left_out,
        [LeftOut {
            pid: 460,
            end: ChainEnd::Unverified {
                ppid: 300,
                reason: Reason::NeedsElevation,
            },
        }]
    );
}

#[test]
fn a_reused_pid_with_no_child_that_could_inherit_the_socket_is_refused() {
    // Windows: the socket on 8000 was created 10 min ago by PID 700, which
    // exited; the process now numbered 700 started 1 min ago.
    let f = facts(
        vec![win_socket(700, 600, true)],
        vec![
            row(100, None, 3600, r"C:\Windows\explorer.exe"),
            row(700, Some(100), 60, r"C:\Windows\System32\notepad.exe"),
            // A child of the new 700: not an heir.
            row(710, Some(700), 30, r"C:\Windows\System32\conhost.exe"),
            // A child of the old 700 that started before the socket existed:
            // it can't have inherited it.
            row(720, Some(700), 900, r"C:\tools\agent.exe"),
        ],
        Vec::new(),
    );
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(plan.refusals, [Refusal::PidReused { pid: 700 }]);
    assert!(plan.targets.is_empty());
    assert_eq!(plan.root, None);
}

#[test]
fn a_reused_pid_plans_the_children_that_may_have_inherited_the_socket() {
    // The old 700 created the socket 10 min ago and started 730 a minute
    // later, then exited; 730 may hold the socket through an inherited
    // handle. The new 700 and its child are left alone.
    let f = facts(
        vec![win_socket(700, 600, true)],
        vec![
            row(100, None, 3600, r"C:\Windows\explorer.exe"),
            row(700, Some(100), 60, r"C:\Windows\System32\notepad.exe"),
            row(710, Some(700), 30, r"C:\Windows\System32\conhost.exe"),
            row(730, Some(700), 540, r"C:\app\worker.exe"),
            row(740, Some(730), 500, r"C:\app\helper.exe"),
        ],
        Vec::new(),
    );
    let plan = plan_kill(&f, &NAVAJA);
    assert!(!plan.is_refused(), "{:?}", plan.refusals);
    assert_eq!(pids(&plan), [740, 730]);
    assert_eq!(plan.targets[1].role, Role::Heir);
    assert_eq!(plan.root, None);
    // The socket's PID names the later process, which the plan doesn't reach.
    assert_eq!(plan.outside, [Field::Value(700)]);
}

#[test]
fn pid_4_is_refused() {
    let f = facts(
        vec![win_socket(4, 600, false)],
        vec![ProcessRow {
            pid: 4,
            ppid: Some(0),
            started_ms: Field::Value(NOW - 9_000_000),
            image: Field::Value("System".into()),
        }],
        Vec::new(),
    );
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(plan.refusals, [Refusal::SystemPid { pid: 4 }]);
    assert!(plan.targets.is_empty());
}

#[test]
fn pid_1_is_refused_without_listing_the_machine() {
    // PID 1 (here launchd as init) holds the port, as with socket
    // activation. The plan is refused once, not once per process below it.
    let f = facts(
        vec![socket(1)],
        vec![
            row(1, None, 9000, "/sbin/launchd"),
            row(100, Some(1), 3600, "/usr/bin/bash"),
            row(200, Some(100), 60, "/usr/bin/node"),
        ],
        Vec::new(),
    );
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(plan.refusals, [Refusal::SystemPid { pid: 1 }]);
    assert!(plan.targets.is_empty());
}

#[test]
fn svchost_is_refused() {
    let plan = plan_kill(
        &holder_named(1068, r"C:\Windows\System32\svchost.exe"),
        &NAVAJA,
    );
    assert_eq!(plan.refusals, [Refusal::Svchost { pid: 1068 }]);
}

#[test]
fn launchd_is_refused() {
    // A per-user launchd has a PID other than 1.
    let plan = plan_kill(&holder_named(501, "/sbin/launchd"), &NAVAJA);
    assert_eq!(
        plan.refusals,
        [Refusal::Critical {
            pid: 501,
            name: "launchd".into()
        }]
    );
}

#[test]
fn navaja_itself_is_refused() {
    // The test binary stands in for Navaja, holding the port itself.
    let me = NavajaProcess::current();
    let mut f = holder_named(me.pid, "/opt/navaja/navaja");
    f.sockets[0].uid = me
        .uid
        .map_or(Field::Unavailable(Reason::NotSupported), Field::Value);
    let plan = plan_kill(&f, &me);
    assert_eq!(plan.refusals, [Refusal::Navaja { pid: me.pid }]);
}

#[test]
fn the_compositor_is_refused() {
    for (image, name) in [
        (r"C:\Windows\System32\dwm.exe", "dwm.exe"),
        ("/usr/bin/gnome-shell", "gnome-shell"),
        ("/usr/bin/kwin_wayland", "kwin_wayland"),
        ("/usr/bin/Xwayland", "Xwayland"),
        ("/usr/lib/xorg/Xorg", "Xorg"),
        (
            "/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer",
            "WindowServer",
        ),
    ] {
        let plan = plan_kill(&holder_named(700, image), &NAVAJA);
        assert_eq!(
            plan.refusals,
            [Refusal::Compositor {
                pid: 700,
                name: name.into()
            }],
            "{image}"
        );
    }
}

#[test]
fn critical_system_processes_are_refused() {
    for name in [
        "csrss.exe",
        "wininit.exe",
        "winlogon.exe",
        "LSASS.EXE",
        "services.exe",
        "smss.exe",
    ] {
        let plan = plan_kill(
            &holder_named(700, &format!(r"C:\Windows\System32\{name}")),
            &NAVAJA,
        );
        assert_eq!(
            plan.refusals,
            [Refusal::Critical {
                pid: 700,
                name: name.into()
            }]
        );
    }
}

#[test]
fn container_wsl_and_webkit_processes_are_refused_until_m5() {
    let cases = [
        (
            "/usr/bin/docker-proxy",
            Refusal::Container {
                pid: 700,
                name: "docker-proxy".into(),
            },
        ),
        (
            "/usr/bin/containerd-shim-runc-v2",
            Refusal::Container {
                pid: 700,
                name: "containerd-shim-runc-v2".into(),
            },
        ),
        (
            r"C:\Program Files\Docker\Docker\resources\com.docker.backend.exe",
            Refusal::Container {
                pid: 700,
                name: "com.docker.backend.exe".into(),
            },
        ),
        (
            r"C:\Program Files\WSL\wslrelay.exe",
            Refusal::Wsl {
                pid: 700,
                name: "wslrelay.exe".into(),
            },
        ),
        (
            "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.Networking.xpc/Contents/MacOS/com.apple.WebKit.Networking",
            Refusal::WebKit {
                pid: 700,
                name: "com.apple.WebKit.Networking".into(),
            },
        ),
    ];
    for (image, refusal) in cases {
        let plan = plan_kill(&holder_named(700, image), &NAVAJA);
        assert_eq!(plan.refusals, [refusal], "{image}");
    }
}

#[test]
fn navajas_children_and_ancestors_are_refused() {
    // Navaja (9000) runs under a terminal (100) and started a webview
    // (9100). A dev server R (300) in the same terminal is fine.
    let base = || {
        facts(
            Vec::new(),
            vec![
                row(100, None, 3600, "/usr/bin/bash"),
                row(9_000, Some(100), 600, "/opt/navaja/navaja"),
                row(
                    9_100,
                    Some(9_000),
                    590,
                    "/usr/lib/webkitgtk-6.0/WebKitWebProcess",
                ),
                row(300, Some(100), 60, "/usr/bin/node"),
            ],
            Vec::new(),
        )
    };
    let mut f = base();
    f.sockets.push(socket(9_100));
    assert_eq!(
        plan_kill(&f, &NAVAJA).refusals,
        [Refusal::Navaja { pid: 9_100 }]
    );
    let mut f = base();
    f.sockets.push(socket(100));
    assert_eq!(
        plan_kill(&f, &NAVAJA).refusals,
        [Refusal::NavajaAncestor { pid: 100 }]
    );
    let mut f = base();
    f.sockets.push(socket(300));
    let plan = plan_kill(&f, &NAVAJA);
    assert!(!plan.is_refused());
    assert_eq!(pids(&plan), [300]);
}

#[test]
fn a_tree_that_reaches_a_denied_process_is_refused_whole() {
    // R started Navaja: killing R's tree would kill Navaja.
    let f = facts(
        vec![socket(300)],
        vec![
            row(300, None, 600, "/usr/bin/node"),
            row(9_000, Some(300), 60, "/opt/navaja/navaja"),
            row(400, Some(300), 50, "/usr/bin/node"),
        ],
        Vec::new(),
    );
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(plan.refusals, [Refusal::NavajaAncestor { pid: 300 }]);
    assert!(plan.targets.is_empty());
    // A denied descendant refuses the plan too.
    let mut f = nodemon_tree();
    f.table
        .rows
        .push(row(410, Some(300), 5, "/usr/bin/dockerd"));
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(
        plan.refusals,
        [Refusal::Container {
            pid: 410,
            name: "dockerd".into()
        }]
    );
    assert!(plan.targets.is_empty());
}

#[test]
fn a_zombie_child_is_skipped() {
    let mut f = nodemon_tree();
    f.table.rows.push(ProcessRow {
        pid: 470,
        ppid: Some(300),
        started_ms: Field::Value(NOW - 30_000),
        image: Field::Unavailable(Reason::Exited),
    });
    let plan = plan_kill(&f, &NAVAJA);
    assert!(!plan.is_refused(), "{:?}", plan.refusals);
    assert!(!pids(&plan).contains(&470));
}

#[test]
fn a_holder_without_a_start_time_or_an_image_is_refused() {
    let mut f = holder_named(700, "/usr/bin/node");
    f.table.rows[1].started_ms = Field::Unavailable(Reason::NeedsElevation);
    assert_eq!(
        plan_kill(&f, &NAVAJA).refusals,
        [Refusal::Unverified {
            pid: 700,
            reason: Reason::NeedsElevation
        }]
    );
    let mut f = holder_named(700, "/usr/bin/node");
    f.table.rows[1].image = Field::Unavailable(Reason::Protected);
    assert_eq!(
        plan_kill(&f, &NAVAJA).refusals,
        [Refusal::Unidentified {
            pid: 700,
            reason: Reason::Protected
        }]
    );
    // The details' name is enough to check the denylist.
    f.processes.push(info(700, "node", &["node"]));
    f.processes[0].exe = Field::Unavailable(Reason::Protected);
    assert!(!plan_kill(&f, &NAVAJA).is_refused());
}

#[test]
fn another_users_holder_needs_root() {
    // macOS names root's listener's PID without root (spike S4.2), but
    // Navaja can't signal it.
    let mut f = holder_named(2543, "/usr/bin/python3");
    f.sockets[0].uid = Field::Value(0);
    assert_eq!(
        plan_kill(&f, &NAVAJA).refusals,
        [Refusal::OtherUser {
            pid: 2543,
            uid: 0,
            reason: Reason::NeedsRoot
        }]
    );
    // Navaja running as root may, and Windows has no uid to compare.
    let root = NavajaProcess {
        uid: Some(0),
        ..NAVAJA
    };
    assert!(!plan_kill(&f, &root).is_refused());
    let windows = NavajaProcess {
        uid: None,
        ..NAVAJA
    };
    assert!(!plan_kill(&f, &windows).is_refused());
}

#[test]
fn nothing_held_and_unattributed_sockets_are_refused() {
    let f = facts(
        Vec::new(),
        vec![row(100, None, 60, "/usr/bin/bash")],
        Vec::new(),
    );
    assert_eq!(plan_kill(&f, &NAVAJA).refusals, [Refusal::NotHeld]);

    let mut s = socket(0);
    s.pid = Field::Unavailable(Reason::NeedsRoot);
    s.uid = Field::Value(0);
    let f = facts(vec![s], Vec::new(), Vec::new());
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(
        plan.refusals,
        [Refusal::Unattributed {
            reason: Reason::NeedsRoot
        }]
    );
    assert_eq!(plan.outside, [Field::Unavailable(Reason::NeedsRoot)]);
}

fn unit(pid: u32, heads: bool) -> Finding {
    Finding::SystemdUnit {
        pid,
        unit: "web.service".into(),
        scope: UnitScope::System,
        heads,
    }
}

#[test]
fn a_holder_that_heads_its_systemd_unit_is_stopped_through_the_unit() {
    let mut f = holder_named(700, "/usr/bin/node");
    f.table.rows[1].ppid = Some(1);
    f.table.rows.push(row(1, None, 9000, "/sbin/init"));
    f.findings.push(unit(700, true));
    let plan = plan_kill(&f, &NAVAJA);
    let web = Unit {
        name: "web.service".into(),
        scope: UnitScope::System,
    };
    assert_eq!(
        plan.refusals,
        [Refusal::SystemdUnit {
            pid: 700,
            unit: web.clone()
        }]
    );
    assert_eq!(plan.unit, Some(web));
}

#[test]
fn a_holder_deeper_in_a_unit_is_planned_with_its_unit_named() {
    // The CI runner's case (ADR 0007): the unit is named, the kill planned.
    let mut f = nodemon_tree();
    f.findings
        .extend([unit(100, true), unit(200, false), unit(300, false)]);
    let plan = plan_kill(&f, &NAVAJA);
    assert!(!plan.is_refused(), "{:?}", plan.refusals);
    assert_eq!(pids(&plan), [500, 400, 300]);
    assert_eq!(plan.unit.map(|u| u.name), Some("web.service".into()));
}

#[test]
fn a_descendant_that_holds_the_port_too_is_marked_and_others_are_outside() {
    // uvicorn: the reloader (300) holds the socket and so does its worker
    // (400); another process (800) holds the IPv6 socket.
    let mut f = facts(
        vec![socket(300), socket(400), socket(800)],
        vec![
            row(100, None, 3600, "/usr/bin/bash"),
            row(300, Some(100), 60, "/usr/bin/python3"),
            row(400, Some(300), 50, "/usr/bin/python3"),
            row(800, Some(100), 40, "/usr/bin/python3"),
        ],
        vec![info(
            300,
            "python3",
            &[
                "/venv/bin/python3",
                "/venv/bin/uvicorn",
                "app:app",
                "--reload",
            ],
        )],
    );
    f.sockets[2].family = Family::V6;
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(pids(&plan), [400, 300]);
    assert_eq!(plan.targets[0].role, Role::AlsoHolds);
    assert_eq!(plan.outside, [Field::Value(800)]);
    assert_eq!(
        plan.supervisors,
        [Supervisor {
            pid: 300,
            name: Field::Value("python3".into()),
            kind: SupervisorKind::Uvicorn,
            holds: true,
        }]
    );
}

#[test]
fn pm2s_daemon_holding_the_port_is_refused_and_named_as_the_supervisor() {
    // pm2 in cluster mode: the daemon (300) holds the socket and runs every
    // pm2 app (400 is one), so the plan refuses it, even when it heads the
    // unit `pm2 startup` made, and names it for "pm2 stop".
    let mut f = facts(
        vec![socket(300)],
        vec![
            row(1, None, 9000, "/sbin/init"),
            row(300, Some(1), 600, "/usr/bin/node"),
            row(400, Some(300), 60, "/usr/bin/node"),
        ],
        vec![info(
            300,
            "node",
            &["PM2 v7.1.2: God Daemon (/home/dev/.pm2)"],
        )],
    );
    f.findings.push(unit(300, true));
    let plan = plan_kill(&f, &NAVAJA);
    assert_eq!(plan.refusals, [Refusal::Pm2Daemon { pid: 300 }]);
    assert!(plan.targets.is_empty());
    assert_eq!(
        plan.supervisors,
        [Supervisor {
            pid: 300,
            name: Field::Value("node".into()),
            kind: SupervisorKind::Pm2,
            holds: true,
        }]
    );
}

fn kind(args: &[&str]) -> Option<SupervisorKind> {
    let program = args[0];
    supervisor_kind(&info(1, "x", args), Some(program))
}

#[test]
fn respawners_are_recognised_by_their_command_lines() {
    assert_eq!(
        kind(&[
            "/usr/bin/node",
            "/x/node_modules/nodemon/bin/nodemon.js",
            "--watch",
            "src",
            "s.js"
        ]),
        Some(SupervisorKind::Nodemon)
    );
    assert_eq!(
        kind(&["node", "--watch", "s.js"]),
        Some(SupervisorKind::NodeWatch)
    );
    assert_eq!(
        kind(&[r"C:\node\node.exe", "--watch-path=src", "s.js"]),
        Some(SupervisorKind::NodeWatch)
    );
    // `--watch` after the script is the script's own option.
    assert_eq!(kind(&["node", "s.js", "--watch"]), None);
    assert_eq!(
        kind(&[
            "/usr/share/dotnet/dotnet",
            "/sdk/dotnet-watch/tools/dotnet-watch.dll",
            "run"
        ]),
        Some(SupervisorKind::DotnetWatch)
    );
    // The process dotnet watch runs is not the watcher.
    assert_eq!(
        kind(&["/usr/share/dotnet/dotnet", "run", "-e", "DOTNET_WATCH=1"]),
        None
    );
    assert_eq!(
        kind(&["/opt/watchexec", "--restart", "--", "node", "s.js"]),
        Some(SupervisorKind::Watchexec)
    );
    assert_eq!(
        kind(&["/venv/bin/python3", "-m", "uvicorn", "app:app", "--reload"]),
        Some(SupervisorKind::Uvicorn)
    );
    assert_eq!(
        kind(&["/venv/bin/python3", "-m", "uvicorn", "app:app"]),
        None
    );
    assert_eq!(
        kind(&["PM2 v7.1.2: God Daemon (/home/dev/.pm2)"]),
        Some(SupervisorKind::Pm2)
    );
    assert_eq!(
        kind(&[
            r"C:\node\node.exe",
            r"C:\npm\node_modules\pm2\lib\Daemon.js"
        ]),
        Some(SupervisorKind::Pm2)
    );
    assert_eq!(kind(&["/usr/bin/node", "server.js"]), None);
}

#[test]
fn the_plan_round_trips_through_json() {
    let plan = plan_kill(&nodemon_tree(), &NAVAJA);
    let json = serde_json::to_string(&plan).unwrap();
    assert!(json.contains(r#""role":"holder""#), "{json}");
    let back: KillPlan = serde_json::from_str(&json).unwrap();
    assert_eq!(back, plan);
}
