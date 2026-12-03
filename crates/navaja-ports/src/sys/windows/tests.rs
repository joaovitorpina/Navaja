//! Error mapping and owner verification on hand-built rows, and live tests
//! against this machine's own sockets and processes (windows-2025 in CI,
//! where the job runs elevated).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER};

use super::ffi::{self, RawSocket, ipv4_of, port_of};
use super::process::file_name;
use super::sockets::{Row, verify};
use super::{FILETIME_UNIX_EPOCH, WindowsPlatform, classify, filetime_ms, now_ms};
use crate::model::{
    Detail, Family, Field, PID_REUSE_SLACK_MS, ProcessRow, Proto, Reason, Socket, SocketQuery,
};
use crate::platform::Platform;

/// 2025-12-02T19:06:40Z as a FILETIME and in Unix milliseconds.
const T_FT: i64 = FILETIME_UNIX_EPOCH + 1_764_702_400_000 * 10_000;
const T_MS: i64 = 1_764_702_400_000;

fn row(proto: Proto, pid: u32, created: i64) -> Row {
    Row {
        proto,
        family: Family::V4,
        raw: RawSocket {
            addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 5000,
            pid,
            created,
        },
    }
}

#[test]
fn access_denied_follows_s4_1() {
    // Unelevated, a refusal needs elevation, a PPL's included: unelevated
    // it can't be told from SYSTEM.
    assert_eq!(
        classify(ERROR_ACCESS_DENIED, None, false),
        Reason::NeedsElevation
    );
    assert_eq!(
        classify(ERROR_ACCESS_DENIED, Some(false), false),
        Reason::NeedsElevation
    );
    // A process the OS reports as protected, or any refusal once elevated.
    assert_eq!(
        classify(ERROR_ACCESS_DENIED, Some(true), false),
        Reason::Protected
    );
    assert_eq!(classify(ERROR_ACCESS_DENIED, None, true), Reason::Protected);
    assert_eq!(
        classify(ERROR_INVALID_PARAMETER, None, false),
        Reason::Exited
    );
    assert_eq!(classify(31, None, true), Reason::QueryFailed);
}

#[test]
fn filetimes_become_unix_milliseconds() {
    assert_eq!(filetime_ms(T_FT), Some(T_MS));
    assert_eq!(filetime_ms(FILETIME_UNIX_EPOCH), Some(0));
    assert_eq!(filetime_ms(T_FT + 9_999), Some(T_MS));
    assert_eq!(filetime_ms(0), None, "an unset timestamp");
}

#[test]
fn table_ports_and_addresses_are_in_network_order() {
    // Port 5000 (0x1388) as the tables store it, with junk in the high bits.
    assert_eq!(port_of(0xABCD_8813), 5000);
    assert_eq!(
        ipv4_of(u32::from_ne_bytes([127, 0, 0, 1])),
        Ipv4Addr::LOCALHOST
    );
}

#[test]
fn owner_started_after_the_socket_gets_the_reused_mark() {
    // A hand-built row: the socket was created at T, and PID 700 now names a
    // process that started a minute later.
    let started = |pid: u32| match pid {
        700 => Field::Value(T_MS + 60_000),
        800 => Field::Value(T_MS - 5_000),
        _ => Field::Unavailable(Reason::NeedsElevation),
    };
    let sockets = verify(
        &[
            row(Proto::Tcp, 700, T_FT),
            row(Proto::Tcp, 800, T_FT),
            row(Proto::Udp, 900, T_FT),
            row(Proto::Udp, 800, 0),
        ],
        started,
    );
    let reused: Vec<_> = sockets.iter().map(|s| s.pid_reused.clone()).collect();
    assert_eq!(
        reused,
        [
            Field::Value(true),
            Field::Value(false),
            Field::Unavailable(Reason::NeedsElevation),
            Field::Unavailable(Reason::NotSupported),
        ]
    );
    assert_eq!(sockets[0].created_ms, Field::Value(T_MS));
    assert_eq!(sockets[0].pid, Field::Value(700), "the PID is kept, marked");
    assert_eq!(
        sockets[3].created_ms,
        Field::Unavailable(Reason::NotSupported)
    );
    assert!(
        sockets
            .iter()
            .all(|s| s.uid == Field::Unavailable(Reason::NotSupported))
    );
}

#[test]
fn owner_start_is_asked_once_per_pid() {
    let asked = std::cell::Cell::new(0);
    let sockets = verify(
        &[row(Proto::Tcp, 800, T_FT), row(Proto::Udp, 800, T_FT)],
        |_| {
            asked.set(asked.get() + 1);
            Field::Value(T_MS - 1)
        },
    );
    assert_eq!(sockets.len(), 2);
    assert_eq!(asked.get(), 1);
}

#[test]
fn image_file_names() {
    assert_eq!(
        file_name(r"C:\Program Files\dotnet\dotnet.exe").as_deref(),
        Some("dotnet.exe")
    );
}

// Live tests.

fn own_pid() -> u32 {
    std::process::id()
}

fn own_row() -> ProcessRow {
    WindowsPlatform
        .process_table()
        .expect("process table")
        .get(own_pid())
        .expect("own row")
        .clone()
}

fn all(port: u16) -> SocketQuery {
    SocketQuery {
        tcp: true,
        udp: true,
        port: Some(port),
    }
}

fn mine(sockets: &[Socket], proto: Proto, family: Family, port: u16) -> Socket {
    sockets
        .iter()
        .find(|s| s.proto == proto && s.family == family && s.local_port == port)
        .unwrap_or_else(|| panic!("{proto:?} {family:?} port {port} in {sockets:?}"))
        .clone()
}

/// The checks every socket this process bound must pass: its own PID, a
/// creation time no earlier than this process (the 15.6 ms clock aside),
/// and owner verification accepting it.
fn assert_own(s: &Socket, started: i64) {
    assert_eq!(s.pid, Field::Value(own_pid()), "{s:?}");
    assert_eq!(s.uid, Field::Unavailable(Reason::NotSupported));
    let created = *s.created_ms.value().expect("liCreateTimestamp is set");
    assert!(
        created + PID_REUSE_SLACK_MS >= started && created <= now_ms() + PID_REUSE_SLACK_MS,
        "socket created at {created} ms, this process started at {started} ms, now {} ms",
        now_ms()
    );
    assert_eq!(s.pid_reused, Field::Value(false), "{s:?}");
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test binds its own listener to find it through sockets()"
)]
fn finds_own_tcp_listener_and_verifies_its_owner() {
    let started = *own_row().started_ms.value().expect("own start time");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let sockets = WindowsPlatform
        .sockets(&SocketQuery {
            tcp: true,
            udp: false,
            port: Some(port),
        })
        .expect("sockets");
    let s = mine(&sockets, Proto::Tcp, Family::V4, port);
    assert_eq!(s.local_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_own(&s, started);
    assert!(
        sockets.iter().all(|s| s.local_port == port),
        "the port filter keeps one port: {sockets:?}"
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test binds its own sockets to find them through sockets()"
)]
fn lists_tcp_and_udp_on_ipv4_and_ipv6() {
    let started = *own_row().started_ms.value().expect("own start time");
    let tcp6 = std::net::TcpListener::bind("[::1]:0").expect("bind tcp6");
    let udp4 = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind udp4");
    let udp6 = std::net::UdpSocket::bind("[::1]:0").expect("bind udp6");
    let p_tcp6 = tcp6.local_addr().expect("addr").port();
    let p_udp4 = udp4.local_addr().expect("addr").port();
    let p_udp6 = udp6.local_addr().expect("addr").port();

    let s = mine(
        &WindowsPlatform.sockets(&all(p_tcp6)).expect("sockets"),
        Proto::Tcp,
        Family::V6,
        p_tcp6,
    );
    assert_eq!(s.local_addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
    assert_own(&s, started);

    let s = mine(
        &WindowsPlatform.sockets(&all(p_udp4)).expect("sockets"),
        Proto::Udp,
        Family::V4,
        p_udp4,
    );
    assert_eq!(s.local_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_own(&s, started);

    let s = mine(
        &WindowsPlatform.sockets(&all(p_udp6)).expect("sockets"),
        Proto::Udp,
        Family::V6,
        p_udp6,
    );
    assert_eq!(s.local_addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
    assert_own(&s, started);

    // UDP only when asked for.
    let tcp_only = WindowsPlatform
        .sockets(&SocketQuery {
            tcp: true,
            udp: false,
            port: Some(p_udp4),
        })
        .expect("sockets");
    assert!(
        tcp_only.iter().all(|s| s.proto == Proto::Tcp),
        "{tcp_only:?}"
    );
}

#[test]
fn own_process_reads_every_field_this_issue_covers() {
    let pid = own_pid();
    let row = own_row();
    let exe = std::env::current_exe().expect("current exe");
    let exe = exe.to_string_lossy();
    assert!(
        row.image
            .value()
            .is_some_and(|i| i.eq_ignore_ascii_case(&exe)),
        "{row:?} vs {exe}"
    );
    assert!(row.ppid.is_some(), "{row:?}");

    let info = WindowsPlatform.process(pid, Detail::Why);
    assert_eq!(info.exe, row.image);
    assert_eq!(info.started_ms, row.started_ms, "the same start time");
    assert_eq!(
        info.name.value().map(String::as_str),
        file_name(&exe).as_deref()
    );
    let user = info.user.value().expect("own user");
    assert!(!user.is_empty());
    // #79 reads these.
    assert_eq!(info.cmdline, Field::Unavailable(Reason::NotSupported));
    assert_eq!(info.cwd, Some(Field::Unavailable(Reason::NotSupported)));
    assert_eq!(WindowsPlatform.process(pid, Detail::Basic).cwd, None);
}

#[test]
fn start_time_is_stable_between_snapshots() {
    let first = own_row();
    let second = own_row();
    assert!(first.id().is_some());
    assert_eq!(first.id(), second.id());
}

#[test]
fn a_ppl_gives_values_or_s4_1s_reason() {
    let table = WindowsPlatform.process_table().expect("process table");
    let names = ffi::snapshot().expect("snapshot");
    let Some(wininit) = names
        .iter()
        .find(|e| e.exe_name.eq_ignore_ascii_case("wininit.exe"))
    else {
        panic!("no wininit.exe in the snapshot");
    };
    let info = WindowsPlatform.process(wininit.pid, Detail::Why);
    let row = table.get(wininit.pid).expect("wininit's row");
    // The name is known even when nothing else is: Toolhelp has it.
    assert_eq!(info.name.value().map(String::as_str), Some("wininit.exe"));
    if ffi::elevated() {
        // S4.1, elevated: a PPL's image, start time and user are values.
        assert!(info.exe.value().is_some(), "{info:?}");
        assert!(info.started_ms.value().is_some(), "{info:?}");
        assert!(info.user.value().is_some(), "{info:?}");
        assert!(row.started_ms.value().is_some(), "{row:?}");
    } else {
        // S4.1, unelevated: it refuses even a limited handle.
        for f in [&info.started_ms, &row.started_ms] {
            assert_eq!(f.reason(), Some(Reason::NeedsElevation), "{info:?}");
        }
        assert_eq!(info.exe, Field::Unavailable(Reason::NeedsElevation));
        assert_eq!(info.user, Field::Unavailable(Reason::NeedsElevation));
    }
}

#[test]
fn every_row_has_a_value_or_a_classified_reason() {
    let table = WindowsPlatform.process_table().expect("process table");
    assert!(table.rows.len() > 10, "{} rows", table.rows.len());
    let unclassified: Vec<_> = table
        .rows
        .iter()
        .filter(|r| r.started_ms.reason() == Some(Reason::QueryFailed))
        .collect();
    assert!(
        unclassified.is_empty(),
        "start times S4.1 has no reason for: {unclassified:?}"
    );
    // The Idle process opens nothing, and isn't `Exited`.
    let idle = table.get(0).expect("idle row");
    assert_eq!(idle.started_ms, Field::Unavailable(Reason::Protected));
    assert_eq!(idle.ppid, None);
    let system = table.get(4).expect("System row");
    assert_eq!(system.image, Field::Unavailable(Reason::Protected));
    assert_eq!(system.ppid, None);
}

#[test]
fn a_pid_that_is_gone_is_exited() {
    // PIDs are multiples of 4 well below this one.
    let info = WindowsPlatform.process(0xFFFF_FFF0, Detail::Why);
    assert_eq!(info.exe, Field::Unavailable(Reason::Exited));
    assert_eq!(info.user, Field::Unavailable(Reason::Exited));
    assert_eq!(info.cwd, Some(Field::Unavailable(Reason::Exited)));
}
