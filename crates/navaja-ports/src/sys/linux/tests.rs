//! Parser tests on text fixtures of `/proc/net/*` and cgroup files, and live
//! tests against this machine's own sockets and processes.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use procfs::process::Process;

use super::LinuxPlatform;
use super::cgroup::{UnitCgroup, unit_cgroup};
use super::process::{split_cmdline, started_ms};
use super::sockets::{Entry, Owners, Table, attribute, parse};
use crate::model::{
    Detail, Facts, Family, Field, Finding, ProcessTable, Proto, Reason, SocketQuery, UnitScope,
};
use crate::platform::Platform;

const TCP: &str = include_str!("../../../tests/fixtures/linux/tcp.txt");
const TCP6: &str = include_str!("../../../tests/fixtures/linux/tcp6.txt");
const UDP: &str = include_str!("../../../tests/fixtures/linux/udp.txt");
const UDP6: &str = include_str!("../../../tests/fixtures/linux/udp6.txt");

fn query(tcp: bool, udp: bool) -> SocketQuery {
    SocketQuery {
        tcp,
        udp,
        port: None,
    }
}

fn rows(table: Table, text: &str, q: &SocketQuery) -> Vec<Entry> {
    parse(table, text.as_bytes(), q, procfs::current_system_info()).expect("fixture parses")
}

fn addr(s: &str) -> SocketAddr {
    s.parse().expect("test address")
}

fn entry(proto: Proto, local: &str, uid: u32, inode: u64) -> Entry {
    Entry {
        proto,
        local: addr(local),
        uid,
        inode,
    }
}

// --- /proc/net parsing -------------------------------------------------

#[test]
fn tcp_rows_parse_listeners_only() {
    assert_eq!(
        rows(Table::Tcp, TCP, &query(true, false)),
        vec![
            entry(Proto::Tcp, "127.0.0.1:8080", 1000, 40001),
            entry(Proto::Tcp, "127.0.0.53:53", 991, 21011),
            entry(Proto::Tcp, "0.0.0.0:2049", 0, 0),
        ],
        "established rows are left out"
    );
}

#[test]
fn tcp6_rows_parse() {
    assert_eq!(
        rows(Table::Tcp6, TCP6, &query(true, false)),
        vec![
            entry(Proto::Tcp, "[::1]:8081", 1000, 40002),
            entry(Proto::Tcp, "[::]:8082", 0, 30003),
        ],
        "the TIME_WAIT row is left out"
    );
}

#[test]
fn udp_rows_parse_bound_not_connected() {
    assert_eq!(
        rows(Table::Udp, UDP, &query(false, true)),
        vec![
            entry(Proto::Udp, "127.0.0.53:53", 991, 21010),
            entry(Proto::Udp, "0.0.0.0:5353", 1000, 40003),
        ],
        "the connected DHCP client row is left out"
    );
    assert_eq!(
        rows(Table::Udp6, UDP6, &query(false, true)),
        vec![entry(Proto::Udp, "[::]:5353", 1000, 40004)]
    );
}

#[test]
fn port_filter_keeps_one_port() {
    let q = SocketQuery {
        tcp: true,
        udp: false,
        port: Some(53),
    };
    assert_eq!(
        rows(Table::Tcp, TCP, &q),
        vec![entry(Proto::Tcp, "127.0.0.53:53", 991, 21011)]
    );
}

#[test]
fn tables_follow_the_query() {
    assert_eq!(
        Table::wanted(&query(true, false)),
        vec![Table::Tcp, Table::Tcp6]
    );
    assert_eq!(
        Table::wanted(&query(true, true)),
        vec![Table::Tcp, Table::Tcp6, Table::Udp, Table::Udp6]
    );
}

// --- attribution ---------------------------------------------------------

fn owners(pairs: &[(u64, &[u32])], refused: bool) -> Owners {
    Owners {
        by_inode: pairs
            .iter()
            .map(|(inode, pids)| (*inode, pids.to_vec()))
            .collect::<HashMap<_, _>>(),
        refused,
    }
}

#[test]
fn unreadable_owner_keeps_uid_and_needs_root() {
    let entries = rows(Table::Tcp, TCP, &query(true, false));
    let sockets = attribute(&entries, &owners(&[(40001, &[4242])], true), &|_| true);
    let by_port: HashMap<u16, _> = sockets.iter().map(|s| (s.local_port, s)).collect();

    let own = by_port[&8080];
    assert_eq!(own.pid, Field::Value(4242));
    assert_eq!(own.uid, Field::Value(1000));
    assert_eq!(own.family, Family::V4);
    assert_eq!(own.local_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));

    let resolved = by_port[&53];
    assert_eq!(resolved.pid, Field::Unavailable(Reason::NeedsRoot));
    assert_eq!(resolved.uid, Field::Value(991));

    let kernel = by_port[&2049];
    assert_eq!(kernel.pid, Field::Unavailable(Reason::Protected));
    assert_eq!(kernel.uid, Field::Value(0));

    for s in &sockets {
        assert_eq!(s.created_ms, Field::Unavailable(Reason::NotSupported));
    }
}

#[test]
fn unheld_socket_with_every_fd_read_is_the_kernels_or_gone() {
    let entries = vec![entry(Proto::Tcp, "127.0.0.1:9000", 0, 70)];
    let kept = attribute(&entries, &owners(&[], false), &|_| true);
    assert_eq!(kept[0].pid, Field::Unavailable(Reason::Protected));
    let gone = attribute(&entries, &owners(&[], false), &|_| false);
    assert_eq!(gone[0].pid, Field::Unavailable(Reason::Exited));
}

#[test]
fn shared_listener_gives_one_socket_per_holder() {
    let entries = vec![entry(Proto::Tcp, "[::]:8000", 1000, 77)];
    let sockets = attribute(&entries, &owners(&[(77, &[300, 301, 302])], false), &|_| {
        true
    });
    let pids: Vec<_> = sockets.iter().map(|s| s.pid.clone()).collect();
    assert_eq!(
        pids,
        vec![Field::Value(300), Field::Value(301), Field::Value(302)]
    );
    assert!(
        sockets
            .iter()
            .all(|s| s.family == Family::V6 && s.local_addr == IpAddr::V6(Ipv6Addr::UNSPECIFIED))
    );
}

// --- cgroups -------------------------------------------------------------

fn unit(fixture: &str) -> Option<(String, UnitScope)> {
    unit_cgroup(fixture).map(|u| (u.unit, u.scope))
}

#[test]
fn a_units_cgroup_is_its_own_path_in_its_hierarchy() {
    // A sub-cgroup a service made itself still reads the unit's own cgroup,
    // which holds it.
    assert_eq!(
        unit_cgroup(include_str!(
            "../../../tests/fixtures/linux/cgroup-delegated.txt"
        )),
        Some(UnitCgroup {
            unit: "docker.service".into(),
            scope: UnitScope::System,
            path: "/system.slice/docker.service".into(),
            unified: true,
        })
    );
    assert_eq!(
        unit_cgroup(include_str!(
            "../../../tests/fixtures/linux/cgroup-user-service.txt"
        ))
        .map(|u| u.path),
        Some("/user.slice/user-1000.slice/user@1000.service/app.slice/vite-dev.service".into())
    );
    assert_eq!(
        unit_cgroup(include_str!("../../../tests/fixtures/linux/cgroup-v1.txt"))
            .map(|u| (u.path, u.unified)),
        Some(("/system.slice/nginx.service".into(), false))
    );
}

#[test]
fn unit_members_reads_the_cgroup_and_those_below_it() {
    // A throwaway layout: the unit's cgroup holds this process, and a
    // sub-cgroup the service made holds nothing, then PID 1.
    let root = std::env::temp_dir().join(format!("navaja-heads-{}", std::process::id()));
    let unit_dir = root.join("system.slice/t.service");
    let sub = unit_dir.join("payload");
    std::fs::create_dir_all(&sub).expect("dirs");
    let me = std::process::id();
    std::fs::write(unit_dir.join("cgroup.procs"), format!("{me}\n")).expect("procs");
    std::fs::write(sub.join("cgroup.procs"), "").expect("procs");
    let members = super::unit_members(&unit_dir).expect("members");
    assert_eq!(members, vec![me]);
    std::fs::write(sub.join("cgroup.procs"), "1\n").expect("procs");
    let mut members = super::unit_members(&unit_dir).expect("members");
    members.sort_unstable();
    assert_eq!(members, vec![1, me]);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn cgroup_of_a_system_service() {
    assert_eq!(
        unit(include_str!(
            "../../../tests/fixtures/linux/cgroup-system-service.txt"
        )),
        Some(("systemd-resolved.service".into(), UnitScope::System))
    );
}

#[test]
fn cgroup_of_a_user_service() {
    assert_eq!(
        unit(include_str!(
            "../../../tests/fixtures/linux/cgroup-user-service.txt"
        )),
        Some(("vite-dev.service".into(), UnitScope::User))
    );
}

#[test]
fn cgroup_outside_systemd_services_has_no_unit() {
    for (name, text) in [
        (
            "terminal",
            include_str!("../../../tests/fixtures/linux/cgroup-terminal.txt"),
        ),
        (
            "session",
            include_str!("../../../tests/fixtures/linux/cgroup-session.txt"),
        ),
        (
            "container",
            include_str!("../../../tests/fixtures/linux/cgroup-container.txt"),
        ),
        (
            "user manager",
            include_str!("../../../tests/fixtures/linux/cgroup-user-manager.txt"),
        ),
        ("empty", ""),
    ] {
        assert_eq!(unit(text), None, "{name}");
    }
}

#[test]
fn cgroup_v1_hybrid_and_delegated() {
    assert_eq!(
        unit(include_str!("../../../tests/fixtures/linux/cgroup-v1.txt")),
        Some(("nginx.service".into(), UnitScope::System))
    );
    assert_eq!(
        unit(include_str!(
            "../../../tests/fixtures/linux/cgroup-hybrid.txt"
        )),
        Some(("postgresql@16-main.service".into(), UnitScope::System))
    );
    assert_eq!(
        unit(include_str!(
            "../../../tests/fixtures/linux/cgroup-delegated.txt"
        )),
        Some(("docker.service".into(), UnitScope::System))
    );
}

// --- process details -----------------------------------------------------

#[test]
fn cmdline_splits_on_nul_and_keeps_empty_arguments() {
    assert_eq!(
        split_cmdline(b"node\0server.js\0\0--port\0"),
        vec!["node", "server.js", "", "--port"]
    );
    // Node's process.title (pm2) fills the old arguments with NULs.
    assert_eq!(
        split_cmdline(b"PM2 v7.1.2: God Daemon (/home/dev/.pm2)\0\0\0\0\0\0"),
        vec!["PM2 v7.1.2: God Daemon (/home/dev/.pm2)"]
    );
    assert!(split_cmdline(b"\0\0").is_empty());
    assert_eq!(
        split_cmdline(b"nginx: worker process"),
        vec!["nginx: worker process"]
    );
    assert_eq!(split_cmdline(b"a\xffb\0"), vec!["a\u{fffd}b"]);
    assert!(split_cmdline(b"").is_empty());
}

#[test]
fn start_time_from_ticks_and_boot_time() {
    assert_eq!(
        started_ms(250, 100, 1_700_000_000_000),
        Some(1_700_000_002_500)
    );
    assert_eq!(started_ms(1, 3, 0), Some(333));
    assert_eq!(started_ms(1, 0, 0), None);
}

// --- live, on this machine ---------------------------------------------

fn own_pid() -> u32 {
    std::process::id()
}

fn own_euid() -> u32 {
    Process::myself()
        .and_then(|p| p.status())
        .expect("own status")
        .euid
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test binds its own listener to find it through sockets()"
)]
fn finds_own_tcp_listener_with_own_pid() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let q = SocketQuery {
        tcp: true,
        udp: false,
        port: Some(port),
    };
    let sockets = LinuxPlatform.sockets(&q).expect("sockets");
    let own: Vec<_> = sockets
        .iter()
        .filter(|s| s.local_addr == IpAddr::V4(Ipv4Addr::LOCALHOST))
        .collect();
    assert_eq!(own.len(), 1, "{sockets:?}");
    assert_eq!(own[0].pid, Field::Value(own_pid()));
    assert_eq!(own[0].uid, Field::Value(own_euid()));
    assert_eq!(own[0].proto, Proto::Tcp);
    assert_eq!(own[0].family, Family::V4);
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test binds its own sockets to find them through sockets()"
)]
fn finds_own_udp_and_ipv6_sockets() {
    let udp = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind udp");
    let port = udp.local_addr().expect("local addr").port();
    let mut q = SocketQuery {
        tcp: true,
        udp: false,
        port: Some(port),
    };
    assert!(
        LinuxPlatform
            .sockets(&q)
            .expect("sockets")
            .iter()
            .all(|s| s.proto != Proto::Udp),
        "UDP only when asked"
    );
    q.udp = true;
    let found = LinuxPlatform.sockets(&q).expect("sockets");
    assert!(
        found
            .iter()
            .any(|s| s.proto == Proto::Udp && s.pid == Field::Value(own_pid())),
        "{found:?}"
    );

    // IPv6 may be off on the machine; the test only checks it when it's on.
    if let Ok(v6) = std::net::TcpListener::bind("[::1]:0") {
        let port = v6.local_addr().expect("local addr").port();
        let q = SocketQuery {
            tcp: true,
            udp: false,
            port: Some(port),
        };
        let found = LinuxPlatform.sockets(&q).expect("sockets");
        assert!(
            found.iter().any(|s| s.family == Family::V6
                && s.local_addr == IpAddr::V6(Ipv6Addr::LOCALHOST)
                && s.pid == Field::Value(own_pid())),
            "{found:?}"
        );
    }
}

/// No field anywhere is a blank value: each is a value with content, or a
/// reason (the issue's "none is empty").
fn assert_no_blank(table: &ProcessTable) {
    for row in &table.rows {
        if let Field::Value(image) = &row.image {
            assert!(!image.is_empty(), "pid {} has a blank image", row.pid);
        }
    }
}

#[test]
fn own_process_reads_every_field() {
    let pid = own_pid();
    let info = LinuxPlatform.process(pid, Detail::Why);
    let exe = std::env::current_exe().expect("current exe");
    assert_eq!(info.exe, Field::Value(exe.to_string_lossy().into_owned()));
    assert_eq!(
        info.name.value().map(String::as_str),
        exe.file_name().and_then(|n| n.to_str())
    );
    let cwd = std::env::current_dir().expect("current dir");
    assert_eq!(
        info.cwd,
        Some(Field::Value(cwd.to_string_lossy().into_owned()))
    );
    let args: Vec<String> = std::env::args().collect();
    assert_eq!(info.cmdline, Field::Value(args));
    assert!(info.user.value().is_some_and(|u| !u.is_empty()));

    let table = LinuxPlatform.process_table().expect("process table");
    assert_no_blank(&table);
    let row = table.get(pid).expect("own row");
    assert_eq!(
        row.started_ms, info.started_ms,
        "the table and details agree"
    );
    assert!(row.ppid.is_some());
    let started = *info.started_ms.value().expect("start time");
    assert!(
        started <= table.taken_ms && table.taken_ms - started < 24 * 3600 * 1000,
        "started {started}, table taken {}",
        table.taken_ms
    );

    let basic = LinuxPlatform.process(pid, Detail::Basic);
    assert_eq!(basic.cwd, None, "no working directory unless asked");
}

#[test]
fn start_time_is_stable_between_snapshots() {
    let first = LinuxPlatform.process_table().expect("first");
    let second = LinuxPlatform.process_table().expect("second");
    let row = |t: &ProcessTable| t.get(own_pid()).and_then(|r| r.id());
    assert_eq!(row(&first), row(&second));
}

#[test]
fn another_users_process_gives_s4_1s_reasons() {
    // PID 1 belongs to root on a runner, where the tests don't run as root.
    let Ok(init) = Process::new(1) else { return };
    let Ok(owner) = init.uid() else { return };
    let info = LinuxPlatform.process(1, Detail::Why);
    // Parent, start time, command line and user are readable either way.
    assert!(info.started_ms.value().is_some(), "{info:?}");
    assert!(info.user.value().is_some(), "{info:?}");
    assert!(info.cmdline.value().is_some(), "{info:?}");
    if own_euid() != 0 && owner != own_euid() {
        assert_eq!(info.exe, Field::Unavailable(Reason::NeedsRoot));
        assert_eq!(info.cwd, Some(Field::Unavailable(Reason::NeedsRoot)));
        assert!(info.name.value().is_some(), "the name falls back to comm");
    } else {
        // Root without CAP_SYS_PTRACE (a sandbox) can still be refused.
        for field in [&info.exe, info.cwd.as_ref().expect("asked for why")] {
            assert!(
                field.value().is_some() || field.reason() == Some(Reason::NeedsRoot),
                "{info:?}"
            );
        }
    }
}

#[test]
fn a_pid_that_is_gone_is_exited() {
    let pid_max: u32 = std::fs::read_to_string("/proc/sys/kernel/pid_max")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(4_194_304);
    // PIDs are always below pid_max, so this one never exists.
    let info = LinuxPlatform.process(pid_max, Detail::Why);
    assert_eq!(info.exe, Field::Unavailable(Reason::Exited));
    assert_eq!(info.cwd, Some(Field::Unavailable(Reason::Exited)));
    assert_eq!(
        LinuxPlatform.process(u32::MAX, Detail::Basic).user,
        Field::Unavailable(Reason::Exited)
    );
}

#[test]
fn kernel_threads_are_protected() {
    let table = LinuxPlatform.process_table().expect("process table");
    // In a container the kernel's threads aren't visible; nothing to check.
    let Some(kthread) = table.rows.iter().find(|r| {
        Process::new(i32::try_from(r.pid).unwrap_or(-1))
            .and_then(|p| p.stat())
            .is_ok_and(|s| s.flags & 0x0020_0000 != 0)
    }) else {
        return;
    };
    assert_eq!(kthread.image, Field::Unavailable(Reason::Protected));
    let info = LinuxPlatform.process(kthread.pid, Detail::Why);
    assert_eq!(info.cmdline, Field::Unavailable(Reason::Protected));
    assert!(info.name.value().is_some(), "{info:?}");
}

#[test]
fn another_users_listener_keeps_its_uid() {
    // Ubuntu runners have systemd-resolved on 127.0.0.53:53 as its own user.
    let q = SocketQuery {
        tcp: true,
        udp: false,
        port: Some(53),
    };
    let sockets = LinuxPlatform.sockets(&q).expect("sockets");
    let Some(resolved) = sockets
        .iter()
        .find(|s| s.local_addr == IpAddr::V4(Ipv4Addr::new(127, 0, 0, 53)))
    else {
        return;
    };
    let uid = *resolved.uid.value().expect("uid from /proc/net");
    if own_euid() != 0 && uid != own_euid() {
        assert_eq!(resolved.pid, Field::Unavailable(Reason::NeedsRoot));
    } else {
        assert!(resolved.pid.value().is_some(), "{resolved:?}");
    }
}

#[test]
fn journald_is_found_in_its_system_unit() {
    let table = LinuxPlatform.process_table().expect("process table");
    // Only on a machine that runs systemd: a runner, not a container.
    let Some(pid) = table.rows.iter().map(|r| r.pid).find(|&pid| {
        Process::new(i32::try_from(pid).unwrap_or(-1))
            .and_then(|p| p.stat())
            .is_ok_and(|s| s.comm == "systemd-journal")
    }) else {
        return;
    };
    let facts = Facts {
        port: 1,
        proto: Proto::Tcp,
        now_ms: 0,
        sockets: vec![crate::model::Socket {
            proto: Proto::Tcp,
            family: Family::V4,
            local_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            local_port: 1,
            pid: Field::Value(pid),
            uid: Field::Value(0),
            created_ms: Field::Unavailable(Reason::NotSupported),
            pid_reused: Field::Unavailable(Reason::NotSupported),
        }],
        table: ProcessTable::default(),
        processes: Vec::new(),
        findings: Vec::new(),
    };
    assert_eq!(
        LinuxPlatform.findings(1, Proto::Tcp, &facts),
        vec![Finding::SystemdUnit {
            pid,
            unit: "systemd-journald.service".into(),
            scope: UnitScope::System,
            heads: true,
        }]
    );
    assert!(LinuxPlatform.findings(2, Proto::Tcp, &facts).is_empty());
    assert!(LinuxPlatform.findings(1, Proto::Udp, &facts).is_empty());
}

#[test]
fn every_socket_field_is_a_value_or_a_reason() {
    let sockets = LinuxPlatform.sockets(&query(true, true)).expect("sockets");
    let pids: HashSet<u32> = sockets
        .iter()
        .filter_map(|s| s.pid.value().copied())
        .collect();
    for s in &sockets {
        assert!(s.uid.value().is_some(), "{s:?}");
        assert!(s.local_port != 0, "{s:?}");
    }
    for pid in pids {
        let info = LinuxPlatform.process(pid, Detail::Why);
        for text in [&info.name, &info.exe, &info.user] {
            if let Field::Value(v) = text {
                assert!(!v.is_empty(), "{info:?}");
            }
        }
        if let Field::Value(args) = &info.cmdline {
            assert!(!args.is_empty(), "{info:?}");
        }
    }
}
