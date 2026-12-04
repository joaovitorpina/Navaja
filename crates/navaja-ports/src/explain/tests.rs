use std::net::{IpAddr, Ipv4Addr};

use super::mask::{self, MASK};
use super::{Chain, ChainLink, Fix, Unit, explain};
use crate::gather::gather;
use crate::testing::FakePlatform;
use crate::*;

const NOW: i64 = 1_764_763_200_000;
const V4_ANY: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);

fn socket(pid: Field<u32>) -> Socket {
    Socket {
        proto: Proto::Tcp,
        family: Family::V4,
        local_addr: V4_ANY,
        local_port: 8000,
        pid,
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

/// A terminal > nodemon > node tree with node on the port.
fn nodemon_tree() -> Facts {
    facts(
        vec![socket(Field::Value(300))],
        vec![
            row(100, None, 3600, "/usr/bin/bash"),
            row(200, Some(100), 600, "/usr/bin/node"),
            row(300, Some(200), 60, "/usr/bin/node"),
        ],
        vec![
            info(300, "node", &["node", "server.js"]),
            info(200, "nodemon", &["node", "/usr/bin/nodemon", "server.js"]),
            info(100, "bash", &["bash"]),
        ],
    )
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

#[test]
fn the_holder_has_its_uptime_cwd_command_and_chain_oldest_first() {
    let e = explain(&nodemon_tree());
    let h = e.holder.expect("a holder");
    assert_eq!(h.pid, Field::Value(300));
    assert_eq!(h.name, Field::Value("node".into()));
    assert_eq!(h.uptime_ms, Field::Value(60_000));
    assert_eq!(h.cwd, Field::Value("/home/dev/app".into()));
    assert_eq!(h.command, Field::Value(strings(&["node", "server.js"])));
    let Field::Value(Chain { links, end }) = h.launched_by else {
        panic!("a chain");
    };
    let names: Vec<_> = links.iter().map(|l| l.name.clone()).collect();
    assert_eq!(
        names,
        [
            Field::Value("bash".into()),
            Field::Value("nodemon".into()),
            Field::Value("node".into())
        ]
    );
    assert_eq!(end, ChainEnd::NoParent);
    assert_eq!(e.fix, Fix::Kill);
    assert!(e.also_held_by.is_empty());
}

#[test]
fn explain_reads_only_its_argument() {
    // `explain` takes `&Facts` and nothing else: no Platform and no clock,
    // since the uptime is measured to `now_ms`. So the same facts give the
    // same answer whenever and however often it runs, and moving `now_ms`
    // is the only way to move the uptime.
    let mut f = nodemon_tree();
    let first = explain(&f);
    assert_eq!(explain(&f.clone()), first);
    f.now_ms += 3_600_000;
    let later = explain(&f);
    assert_eq!(later.holder.unwrap().uptime_ms, Field::Value(3_660_000));
}

#[test]
fn explaining_gathered_facts_needs_no_platform_after_gathering() {
    let f = nodemon_tree();
    let platform = FakePlatform::from_facts(&f);
    let gathered = gather(&platform, 8000, Proto::Tcp).unwrap();
    drop(platform);
    let e = explain(&gathered);
    assert_eq!(e.holder.unwrap().pid, Field::Value(300));
}

#[test]
fn the_topmost_holder_comes_first_whatever_the_socket_order() {
    let f = facts(
        vec![
            socket(Field::Value(11)),
            socket(Field::Value(10)),
            socket(Field::Value(12)),
        ],
        vec![
            row(10, None, 600, "/usr/bin/python3"),
            row(11, Some(10), 500, "/usr/bin/python3"),
            row(12, Some(10), 500, "/usr/bin/python3"),
        ],
        vec![
            info(10, "gunicorn", &["gunicorn"]),
            info(11, "gunicorn", &["gunicorn"]),
            info(12, "gunicorn", &["gunicorn"]),
        ],
    );
    let e = explain(&f);
    assert_eq!(e.holder.unwrap().pid, Field::Value(10));
    let others: Vec<_> = e.also_held_by.iter().map(|h| h.pid.clone()).collect();
    assert_eq!(others, [Field::Value(11), Field::Value(12)]);
}

#[test]
fn unattributed_sockets_merge_by_reason_and_uid_and_suggest_an_elevated_kill() {
    let mut a = socket(Field::Unavailable(Reason::NeedsRoot));
    a.uid = Field::Value(0);
    let b = a.clone();
    let e = explain(&facts(vec![a, b], vec![], vec![]));
    let h = e.holder.unwrap();
    assert_eq!(h.pid, Field::Unavailable(Reason::NeedsRoot));
    assert_eq!(h.uid, Field::Value(0));
    assert_eq!(h.cwd, Field::Unavailable(Reason::NeedsRoot));
    assert!(e.also_held_by.is_empty());
    assert_eq!(
        e.fix,
        Fix::KillElevated {
            reason: Reason::NeedsRoot
        }
    );
}

#[test]
fn a_kernel_held_socket_has_no_fix() {
    let e = explain(&facts(
        vec![socket(Field::Unavailable(Reason::Protected))],
        vec![],
        vec![],
    ));
    assert_eq!(
        e.fix,
        Fix::Unavailable {
            reason: Reason::Protected
        }
    );
}

#[test]
fn pid_1_is_never_suggested_for_a_kill() {
    let e = explain(&facts(
        vec![socket(Field::Value(1))],
        vec![row(1, None, 9000, "/usr/lib/systemd/systemd")],
        vec![info(1, "systemd", &["/sbin/init"])],
    ));
    assert_eq!(
        e.fix,
        Fix::Unavailable {
            reason: Reason::Protected
        }
    );
}

#[test]
fn a_reused_pid_hides_the_later_process_and_has_no_fix() {
    let mut s = socket(Field::Value(300));
    s.pid_reused = Field::Value(true);
    let mut f = nodemon_tree();
    f.sockets = vec![s];
    let e = explain(&f);
    let h = e.holder.unwrap();
    assert!(h.pid_reused);
    assert_eq!(h.name, Field::Unavailable(Reason::Exited));
    assert_eq!(h.command, Field::Unavailable(Reason::Exited));
    assert_eq!(h.launched_by, Field::Unavailable(Reason::Exited));
    assert_eq!(
        e.fix,
        Fix::Unavailable {
            reason: Reason::Exited
        }
    );
}

/// A process in a user unit, heading it when no other process in the unit
/// started before it.
fn unit_finding(pid: u32, unit: &str) -> Finding {
    Finding::SystemdUnit {
        pid,
        unit: unit.into(),
        scope: UnitScope::User,
        heads: true,
    }
}

/// A process in a user unit that something older in the unit launched or
/// left behind.
fn unit_member(pid: u32, unit: &str) -> Finding {
    Finding::SystemdUnit {
        pid,
        unit: unit.into(),
        scope: UnitScope::User,
        heads: false,
    }
}

fn user_unit(name: &str) -> Unit {
    Unit {
        name: name.into(),
        scope: UnitScope::User,
    }
}

#[test]
fn a_unit_the_holder_heads_becomes_the_fix() {
    // systemd-run --user node server.js: the holder is the unit's first
    // process, and its parent (the user manager) is in no unit.
    let mut f = nodemon_tree();
    f.findings.push(unit_finding(300, "dev.service"));
    let e = explain(&f);
    assert_eq!(e.holder.unwrap().unit, Some(user_unit("dev.service")));
    assert_eq!(
        e.fix,
        Fix::StopUnit {
            unit: user_unit("dev.service")
        }
    );
}

#[test]
fn pm2s_daemon_gets_pm2_stop_even_when_it_heads_a_unit() {
    // `pm2 startup` runs the daemon as a unit's first process; stopping the
    // unit would stop every pm2 app, as killing the daemon would.
    let mut f = nodemon_tree();
    f.processes[0].cmdline = Field::Value(strings(&["PM2 v7.1.2: God Daemon (/home/dev/.pm2)"]));
    f.findings.push(unit_finding(300, "pm2-dev.service"));
    assert_eq!(explain(&f).fix, Fix::StopPm2App);
}

#[test]
fn a_holder_whose_parent_runs_in_another_unit_still_heads_its_own() {
    let mut f = nodemon_tree();
    f.findings.push(unit_finding(300, "dev.service"));
    f.findings.push(unit_finding(200, "other.service"));
    assert_eq!(
        explain(&f).fix,
        Fix::StopUnit {
            unit: user_unit("dev.service")
        }
    );
}

#[test]
fn a_holder_deeper_in_a_unit_is_killed_and_the_unit_still_named() {
    // A CI runner's agent, or a terminal running as a service: the server's
    // parents run in the same unit, so stopping it would stop them too.
    let mut f = nodemon_tree();
    f.findings
        .push(unit_finding(100, "hosted-compute-agent.service"));
    for pid in [300, 200] {
        f.findings
            .push(unit_member(pid, "hosted-compute-agent.service"));
    }
    let e = explain(&f);
    assert_eq!(
        e.holder.unwrap().unit,
        Some(user_unit("hosted-compute-agent.service"))
    );
    assert_eq!(e.fix, Fix::Kill);
}

#[test]
fn a_parent_in_the_same_unit_keeps_the_unit_from_being_the_fix() {
    // Parent and child started in the same clock tick, so the platform
    // found that both head the unit; the parent still decides.
    let mut f = nodemon_tree();
    for pid in [300, 200] {
        f.findings.push(unit_finding(pid, "dev.service"));
    }
    assert_eq!(explain(&f).fix, Fix::Kill);
}

#[test]
fn a_daemon_left_in_a_unit_is_killed_though_its_parent_is_outside() {
    // pm2's daemon on the CI runner: it started inside the runner's agent
    // unit, and the kernel gave it to PID 1 when its launcher exited, so its
    // parent is in no unit, but older processes run in the unit.
    let mut f = nodemon_tree();
    f.findings
        .push(unit_member(300, "hosted-compute-agent.service"));
    let e = explain(&f);
    assert_eq!(
        e.holder.unwrap().unit,
        Some(user_unit("hosted-compute-agent.service"))
    );
    assert_eq!(e.fix, Fix::Kill);
}

#[test]
fn a_unit_only_an_ancestor_runs_in_is_named_but_not_the_fix() {
    let mut f = nodemon_tree();
    f.findings.push(unit_finding(200, "dev.service"));
    let e = explain(&f);
    assert_eq!(e.holder.unwrap().unit, Some(user_unit("dev.service")));
    assert_eq!(e.fix, Fix::Kill);
}

#[test]
fn a_holder_whose_chain_ends_at_it_heads_its_unit() {
    let mut f = nodemon_tree();
    // PID 200 now names a process that started after the holder.
    f.table.rows[1] = row(200, Some(100), 1, "/usr/bin/other");
    f.findings.push(unit_finding(300, "dev.service"));
    f.findings.push(unit_member(200, "dev.service"));
    assert_eq!(
        explain(&f).fix,
        Fix::StopUnit {
            unit: user_unit("dev.service")
        }
    );
}

#[test]
fn a_stale_parent_ends_the_chain_as_gone() {
    let mut f = nodemon_tree();
    // PID 200 now names a process that started after the holder.
    f.table.rows[1] = row(200, Some(100), 1, "/usr/bin/other");
    let e = explain(&f);
    let Field::Value(chain) = e.holder.unwrap().launched_by else {
        panic!("a chain")
    };
    assert_eq!(
        chain.links,
        [ChainLink {
            pid: 300,
            name: Field::Value("node".into())
        }]
    );
    assert_eq!(chain.end, ChainEnd::ParentGone { ppid: 200 });
}

#[test]
fn a_name_falls_back_to_the_image_file_name() {
    let mut f = nodemon_tree();
    f.processes[0].name = Field::Unavailable(Reason::NeedsRoot);
    f.table.rows[2].image = Field::Value(r"C:\Program Files\nodejs\node.exe".into());
    assert_eq!(
        explain(&f).holder.unwrap().name,
        Field::Value("node.exe".into())
    );
}

#[test]
fn no_socket_means_no_holder_and_nothing_to_fix() {
    let e = explain(&facts(vec![], vec![], vec![]));
    assert_eq!(e.holder, None);
    assert_eq!(e.fix, Fix::Nothing);
}

// --- Masking (explain/mask.rs). The fake secrets live here, in the test
// source, never in fixtures or snapshots (roadmap §2, Secrets in fixtures),
// and the token-shaped ones are built at run time.

#[test]
fn arguments_matching_the_masking_rule_are_masked_in_the_command_line() {
    let github = format!("ghp_{}", "x".repeat(36));
    let jwt = format!(
        "eyJ{}.eyJ{}.{}",
        "a".repeat(10),
        "b".repeat(20),
        "c".repeat(20)
    );
    let mut f = nodemon_tree();
    f.processes[0].cmdline = Field::Value(vec![
        "node".into(),
        "server.js".into(),
        "--password=hunter2".into(),
        "--api-key".into(),
        "not-a-real-key".into(),
        "DB_PASSWORD=hunter2".into(),
        "--db".into(),
        "postgres://app:hunter2@localhost:5432/app".into(),
        "-H".into(),
        "Authorization: Bearer abc".into(),
        github,
        format!("--session={jwt}"),
        "--port".into(),
        "8000".into(),
    ]);
    let e = explain(&f);
    let Field::Value(cmd) = e.holder.unwrap().command else {
        panic!("a command")
    };
    assert_eq!(
        cmd,
        strings(&[
            "node",
            "server.js",
            "--password=***",
            "--api-key",
            MASK,
            "DB_PASSWORD=***",
            "--db",
            "postgres://app:***@localhost:5432/app",
            "-H",
            "Authorization: ***",
            MASK,
            "--session=***",
            "--port",
            "8000",
        ])
    );
    assert!(!cmd.iter().any(|a| a.contains("hunter2")));
}

#[test]
fn bearer_tokens_are_masked_alone_or_inline() {
    assert_eq!(
        mask::args(&strings(&["curl", "-H", "Bearer", "abc.def"])),
        strings(&["curl", "-H", "Bearer", MASK])
    );
    assert_eq!(
        mask::args(&strings(&["Bearer abc.def"])),
        strings(&["Bearer ***"])
    );
}

#[test]
fn a_secret_flag_does_not_mask_a_following_flag() {
    assert_eq!(
        mask::args(&strings(&["mongod", "--auth", "--port", "27017"])),
        strings(&["mongod", "--auth", "--port", "27017"])
    );
}

#[test]
fn ordinary_arguments_are_left_alone() {
    let args = strings(&[
        "dotnet",
        "run",
        "--project",
        "Api",
        "--keep-alive",
        "PATH=/usr/bin",
        "https://example.com/a?b=c",
        "http://user@host/",
        "--author=me",
        "sk-short",
    ]);
    assert_eq!(mask::args(&args), args);
}

#[test]
fn token_shapes_are_masked() {
    let shapes = [
        format!("ghs_{}", "A".repeat(36)),
        format!("github_pat_{}", "B".repeat(40)),
        format!("glpat-{}", "c".repeat(20)),
        format!("xoxb-{}", "1".repeat(24)),
        format!("sk_live_{}", "d".repeat(24)),
        format!("sk-{}", "e".repeat(40)),
        format!("AKIA{}", "Z".repeat(16)),
    ];
    for shape in shapes {
        assert_eq!(mask::args(std::slice::from_ref(&shape)), [MASK], "{shape}");
    }
}

#[test]
fn a_password_glued_to_mysqls_p_is_masked() {
    assert_eq!(
        mask::args(&strings(&["mysql", "-uroot", "-psecret", "-P", "3306"])),
        strings(&["mysql", "-uroot", "-p***", "-P", "3306"])
    );
    assert_eq!(
        mask::args(&strings(&[
            r"C:\Program Files\MariaDB 11\bin\MariaDB-Dump.exe",
            "-pp4ss",
            "db"
        ])),
        strings(&[
            r"C:\Program Files\MariaDB 11\bin\MariaDB-Dump.exe",
            "-p***",
            "db"
        ])
    );
}

#[test]
fn a_bare_p_and_other_programs_p_flags_are_left_alone() {
    let prompt = strings(&["/usr/bin/mysql", "-u", "root", "-p", "app"]);
    assert_eq!(mask::args(&prompt), prompt);
    let other = strings(&["ssh", "-p2222", "host"]);
    assert_eq!(mask::args(&other), other);
    let server = strings(&["mysqld", "-psomething"]);
    assert_eq!(mask::args(&server), server);
}
