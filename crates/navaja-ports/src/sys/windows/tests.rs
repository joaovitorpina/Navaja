//! Error mapping, owner verification, command-line splitting and the PEB
//! layout on hand-built input and the version fixtures, and live tests
//! against this machine's own sockets and processes and child processes,
//! 64-bit and WOW64 (windows-2025 in CI, where the job runs elevated).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER};

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use super::args::split;
use super::ffi::{self, PEB_OPENS, Process, RawSocket, ipv4_of, port_of};
use super::fixture::{self, redact_arguments};
use super::peb::{self, Memory, Param, Peb, PebError};
use super::process::{file_name, peb_string, trim_dir};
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
    // std splits this process's command line by the same rules.
    let args: Vec<String> = std::env::args().collect();
    assert_eq!(info.cmdline, Field::Value(args));
    let cwd = std::env::current_dir().expect("current dir");
    assert_eq!(
        info.cwd,
        Some(Field::Value(cwd.to_string_lossy().into_owned()))
    );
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
        // The command line needs only the limited handle; the PEB is
        // protected.
        assert!(info.cmdline.value().is_some(), "{info:?}");
        assert_eq!(info.cwd, Some(Field::Unavailable(Reason::Protected)));
    } else {
        // S4.1, unelevated: it refuses even a limited handle.
        for f in [&info.started_ms, &row.started_ms] {
            assert_eq!(f.reason(), Some(Reason::NeedsElevation), "{info:?}");
        }
        assert_eq!(info.exe, Field::Unavailable(Reason::NeedsElevation));
        assert_eq!(info.user, Field::Unavailable(Reason::NeedsElevation));
        assert_eq!(info.cmdline, Field::Unavailable(Reason::NeedsElevation));
        assert_eq!(info.cwd, Some(Field::Unavailable(Reason::NeedsElevation)));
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
    assert_eq!(info.cmdline, Field::Unavailable(Reason::Exited));
    assert_eq!(info.cwd, Some(Field::Unavailable(Reason::Exited)));
}

// Command lines, working directories and the PEB (#79).

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn command_lines_split_like_the_c_runtime() {
    // Microsoft's table for the C runtime's parsing, after a program.
    let cases: &[(&str, &[&str])] = &[
        (r#"p "abc" d e"#, &["p", "abc", "d", "e"]),
        (r#"p a\\b d"e f"g h"#, &["p", r"a\\b", "de fg", "h"]),
        (r#"p a\\\"b c d"#, &["p", r#"a\"b"#, "c", "d"]),
        (r#"p a\\\\"b c" d e"#, &["p", r"a\\b c", "d", "e"]),
        (r#"p a"b"" c d"#, &["p", r#"ab" c d"#]),
        // Empty arguments, blanks, tabs and a quote left open.
        (r#"p "" x"#, &["p", "", "x"]),
        ("p \t a  b \t", &["p", "a", "b"]),
        (r#"p "open to the end"#, &["p", "open to the end"]),
        (r#"p """#, &["p", ""]),
        (r"p back\slash\", &["p", r"back\slash\"]),
        // The program: quotes toggle, backslashes are literal.
        (
            r#""C:\Program Files\app.exe" --x"#,
            &[r"C:\Program Files\app.exe", "--x"],
        ),
        (r#"C:\a"b c"\d.exe e"#, &[r"C:\ab c\d.exe", "e"]),
        (r"C:\tools\x.exe", &[r"C:\tools\x.exe"]),
    ];
    for (line, want) in cases {
        assert_eq!(split(line), strings(want), "{line}");
    }
    assert!(split("").is_empty());
}

#[test]
fn working_directories_lose_the_trailing_backslash_but_not_on_a_root() {
    assert_eq!(trim_dir(r"C:\work\"), r"C:\work");
    assert_eq!(trim_dir(r"C:\work"), r"C:\work");
    assert_eq!(trim_dir(r"C:\"), r"C:\");
    assert_eq!(trim_dir(r"\\server\share\"), r"\\server\share");
}

/// Memory built by hand: little-endian values at addresses.
#[derive(Default)]
struct Fake(HashMap<u64, Vec<u8>>);

impl Fake {
    fn put(&mut self, at: u64, bytes: &[u8]) -> &mut Self {
        self.0.insert(at, bytes.to_vec());
        self
    }

    fn utf16(&mut self, at: u64, s: &str) -> &mut Self {
        let b: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
        self.put(at, &b)
    }
}

impl Memory for Fake {
    fn read(&self, addr: u64, len: usize) -> Result<Vec<u8>, u32> {
        self.0
            .get(&addr)
            .filter(|b| b.len() >= len)
            .map(|b| b[..len].to_vec())
            .ok_or(299)
    }
}

/// A 64-bit UNICODE_STRING.
fn us64(len: u16, buf: u64) -> Vec<u8> {
    [
        &len.to_le_bytes()[..],
        &len.to_le_bytes(),
        &[0; 4],
        &buf.to_le_bytes(),
    ]
    .concat()
}

/// A 32-bit UNICODE_STRING.
fn us32(len: u16, buf: u32) -> Vec<u8> {
    [
        &len.to_le_bytes()[..],
        &len.to_le_bytes(),
        &buf.to_le_bytes(),
    ]
    .concat()
}

#[test]
fn the_peb_layout_reads_64_bit_and_wow64_parameters() {
    let (cmd, cwd) = (r#""C:\a.exe" b"#, r"C:\w\");
    let mut m = Fake::default();
    // 64-bit: PEB at 0x1000, parameters at 0x2000, normalized.
    m.put(0x1020, &0x2000u64.to_le_bytes())
        .put(0x2008, &1u32.to_le_bytes())
        .put(0x2070, &us64(24, 0x3000))
        .put(0x2038, &us64(10, 0x4000))
        .utf16(0x3000, cmd)
        .utf16(0x4000, cwd);
    // WOW64: 32-bit PEB at 0x5000, parameters at 0x6000, not yet
    // normalized, so the buffers are offsets from the parameters.
    m.put(0x5010, &0x6000u32.to_le_bytes())
        .put(0x6008, &0u32.to_le_bytes())
        .put(0x6040, &us32(24, 0x100))
        .put(0x6024, &us32(10, 0x200))
        .utf16(0x6100, cmd)
        .utf16(0x6200, cwd);
    for at in [Peb::Native(0x1000), Peb::Wow64(0x5000)] {
        assert_eq!(
            peb::read(&m, at, Param::CommandLine),
            Ok(cmd.to_owned()),
            "{at:?}"
        );
        assert_eq!(
            peb::read(&m, at, Param::CurrentDirectory),
            Ok(cwd.to_owned()),
            "{at:?}"
        );
    }
}

#[test]
fn the_peb_layout_reports_what_stopped_it() {
    let mut m = Fake::default();
    m.put(0x1020, &0u64.to_le_bytes());
    // No PEB (a minimal process), or no parameters yet.
    assert_eq!(
        peb::read(&m, Peb::Native(0), Param::CommandLine),
        Err(PebError::NoParameters)
    );
    assert_eq!(
        peb::read(&m, Peb::Native(0x1000), Param::CommandLine),
        Err(PebError::NoParameters)
    );
    // An odd length, or a length past the maximum.
    let mut m = Fake::default();
    m.put(0x1020, &0x2000u64.to_le_bytes())
        .put(0x2008, &1u32.to_le_bytes())
        .put(0x2070, &us64(3, 0x3000))
        .put(
            0x2038,
            &[
                &8u16.to_le_bytes()[..],
                &4u16.to_le_bytes(),
                &[0; 4],
                &0x4000u64.to_le_bytes(),
            ]
            .concat(),
        );
    assert_eq!(
        peb::read(&m, Peb::Native(0x1000), Param::CommandLine),
        Err(PebError::BadString)
    );
    assert_eq!(
        peb::read(&m, Peb::Native(0x1000), Param::CurrentDirectory),
        Err(PebError::BadString)
    );
    // A read the OS refused keeps its error; an empty string is empty.
    assert_eq!(
        peb::read(&m, Peb::Wow64(0x9000), Param::CommandLine),
        Err(PebError::Os(299))
    );
    m.put(0x2070, &us64(0, 0));
    assert_eq!(
        peb::read(&m, Peb::Native(0x1000), Param::CommandLine),
        Ok(String::new())
    );
}

#[test]
fn redaction_keeps_the_program_and_the_layout() {
    let line: Vec<u16> = r#""C:\x y\cmd.exe" /k "a b" c\"d"#.encode_utf16().collect();
    let out = String::from_utf16_lossy(&redact_arguments(&line));
    assert_eq!(out, r#""C:\x y\cmd.exe" xx "x x" x\"x"#);
    assert_eq!(redact_arguments(&line).len(), line.len());
}

#[test]
fn every_version_fixture_replays_through_the_peb_layout() {
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixture::dir())
        .expect("fixture dir")
        .map(|e| e.expect("entry").path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("peb-") && n.ends_with(".json"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no PEB version fixtures");
    for path in &files {
        let (os, targets) = fixture::load(path);
        let kinds: Vec<_> = targets.iter().map(|t| t.peb).collect();
        assert!(
            kinds.iter().any(|p| matches!(p, Peb::Native(_)))
                && kinds.iter().any(|p| matches!(p, Peb::Wow64(_))),
            "{}: a 64-bit and a WOW64 target",
            path.display()
        );
        for t in &targets {
            let at = format!("{} ({os}), {}", path.display(), t.label);
            assert_eq!(
                peb::read(&t.memory, t.peb, Param::CommandLine).as_ref(),
                Ok(&t.command_line),
                "{at}"
            );
            assert_eq!(
                peb::read(&t.memory, t.peb, Param::CurrentDirectory).as_ref(),
                Ok(&t.current_directory),
                "{at}"
            );
            // The program is kept and the rest is redacted.
            let args = split(&t.command_line);
            assert!(args[0].to_ascii_lowercase().ends_with("cmd.exe"), "{at}");
            assert!(
                args[1..]
                    .iter()
                    .all(|a| a.chars().all(|c| matches!(c, 'x' | '"' | '\\' | ' ' | '\t'))),
                "{at}: {args:?}"
            );
        }
    }
}

/// `cmd.exe` from `C:\Windows\System32` (64-bit) or `SysWOW64` (32-bit).
fn cmd_exe(system_dir: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    format!(r"{root}\{system_dir}\cmd.exe")
}

/// Arguments with spaces, quotes, backslashes, a tab and an empty one. `cmd`
/// echoes the marker once it is running, then `rem` ignores the rest, and
/// `/k` keeps it waiting on stdin.
const CHILD_ARGS: &[&str] = &[
    "/d",
    "/k",
    "echo",
    "navaja-ready",
    "&",
    "rem",
    "two words",
    r#"quote"inside"#,
    r"dir with\",
    r"back\slash",
    "",
    "tab\there",
];

/// A running `cmd.exe`, killed when dropped.
struct Cmd(Child);

impl Drop for Cmd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the test starts a child with known arguments and working directory to read them back"
)]
fn start_cmd(exe: &str, cwd: &Path) -> Cmd {
    let mut child = std::process::Command::new(exe)
        .args(CHILD_ARGS)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("start {exe}: {e}"));
    // Wait until it has run its first command, so its parameters (the
    // 32-bit ones too) are in place.
    let mut out = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut buf = [0u8; 256];
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
            if seen.windows(12).any(|w| w == b"navaja-ready") {
                let _ = tx.send(());
                break;
            }
        }
    });
    let cmd = Cmd(child);
    rx.recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("{exe} never echoed its marker"));
    cmd
}

/// A fresh working directory for a child.
fn child_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("navaja-79 {} {label}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create dir");
    dir
}

fn reads_a_child_back(system_dir: &str, label: &str, wow64: bool) {
    let exe = cmd_exe(system_dir);
    let dir = child_dir(label);
    let child = start_cmd(&exe, &dir);
    let pid = child.0.id();
    let mut want = vec![exe.clone()];
    want.extend(strings(CHILD_ARGS));
    let dir_s = dir.to_str().expect("a UTF-8 temp dir").to_owned();

    let info = WindowsPlatform.process(pid, Detail::Why);
    assert_eq!(info.cmdline, Field::Value(want.clone()), "{info:?}");
    assert_eq!(info.cwd, Some(Field::Value(dir_s)), "{info:?}");
    assert!(
        info.exe
            .value()
            .is_some_and(|e| e.eq_ignore_ascii_case(&exe)),
        "{info:?}"
    );

    // The PEB holds the same command line: the read used where
    // ProcessCommandLineInformation isn't available.
    let p = Process::open(pid).expect("open child");
    let from_peb = peb_string(pid, &p, Param::CommandLine).expect("PEB command line");
    assert_eq!(split(&from_peb), want);
    let vm = Process::open_for_peb(pid).expect("open child for the PEB");
    let at = vm.peb().expect("PEB address");
    assert_eq!(matches!(at, Peb::Wow64(_)), wow64, "{at:?}");

    drop(child);
    let _ = std::fs::remove_dir(&dir);
}

#[test]
fn reads_a_64_bit_childs_command_line_and_working_directory() {
    reads_a_child_back("System32", "x64", false);
}

#[test]
fn reads_a_wow64_childs_command_line_and_working_directory() {
    reads_a_child_back("SysWOW64", "wow64", true);
}

#[test]
fn only_why_reads_the_peb() {
    let pid = own_pid();
    let peb_opens = || PEB_OPENS.with(std::cell::Cell::get);
    let before = peb_opens();
    WindowsPlatform.sockets(&all(1)).expect("sockets");
    WindowsPlatform.process_table().expect("process table");
    let basic = WindowsPlatform.process(pid, Detail::Basic);
    assert!(basic.cmdline.value().is_some(), "{basic:?}");
    assert_eq!(peb_opens(), before, "sockets, process_table and Basic");
    WindowsPlatform.process(pid, Detail::Why);
    assert_eq!(peb_opens(), before + 1, "Why reads it once");
}

#[test]
fn every_process_gives_a_command_line_or_one_reason() {
    let table = WindowsPlatform.process_table().expect("process table");
    let mut unclassified = Vec::new();
    for row in &table.rows {
        let info = WindowsPlatform.process(row.pid, Detail::Why);
        match &info.cmdline {
            Field::Value(args) => assert!(args.iter().any(|a| !a.is_empty()), "{info:?}"),
            Field::Unavailable(Reason::QueryFailed) => unclassified.push(info.clone()),
            Field::Unavailable(_) => {}
        }
        match &info.cwd {
            Some(Field::Value(dir)) => assert!(!dir.is_empty(), "{info:?}"),
            Some(Field::Unavailable(Reason::QueryFailed)) => unclassified.push(info.clone()),
            Some(Field::Unavailable(_)) => {}
            None => panic!("Why gives a working directory field: {info:?}"),
        }
    }
    // With the raw answers behind each, to classify a new case.
    let raw: Vec<_> = unclassified
        .iter()
        .map(|i| {
            Process::open(i.pid).map(|p| {
                (
                    i.pid,
                    p.command_line(),
                    p.basic(),
                    p.peb(),
                    Process::open_for_peb(i.pid).map(|vm| {
                        vm.peb().map(|at| {
                            (
                                peb::read(&vm, at, Param::CommandLine).map(|s| s.len()),
                                peb::read(&vm, at, Param::CurrentDirectory).map(|s| s.len()),
                            )
                        })
                    }),
                )
            })
        })
        .collect();
    assert!(
        unclassified.is_empty(),
        "command lines or working directories S4.1 has no reason for: {unclassified:#?}\n{raw:#?}"
    );
    // The System process has neither: it is the kernel.
    let system = WindowsPlatform.process(4, Detail::Why);
    assert!(system.cmdline.reason().is_some(), "{system:?}");
}

/// Writes a PEB version fixture for this Windows build to the path in
/// `NAVAJA_PEB_FIXTURE` (tests/fixtures/windows/README.md).
#[test]
#[ignore = "writes a PEB version fixture; run by hand (tests/fixtures/windows/README.md)"]
#[expect(
    clippy::disallowed_methods,
    reason = "asks cmd.exe for the Windows version to record in the fixture"
)]
fn capture_peb_fixture() {
    let out = std::env::var_os("NAVAJA_PEB_FIXTURE").expect("set NAVAJA_PEB_FIXTURE");
    let ver = std::process::Command::new(cmd_exe("System32"))
        .args(["/d", "/c", "ver"])
        .output()
        .expect("ver");
    let os = String::from_utf8_lossy(&ver.stdout).trim().to_owned();
    // A directory with nothing of the machine's user in its name.
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let dir = PathBuf::from(format!(r"{root}\System32\drivers\etc"));
    let mut targets = Vec::new();
    for (system_dir, label) in [("System32", "x64"), ("SysWOW64", "wow64")] {
        let child = start_cmd(&cmd_exe(system_dir), &dir);
        let pid = child.0.id();
        let vm = Process::open_for_peb(pid).expect("open for the PEB");
        let at = vm.peb().expect("PEB address");
        targets.push(fixture::capture(label, &vm, at));
    }
    let doc = serde_json::json!({
        "os": os,
        "how": "capture_peb_fixture: cmd.exe from System32 and SysWOW64, arguments after the program redacted (tests/fixtures/windows/README.md)",
        "targets": targets,
    });
    let text = serde_json::to_string_pretty(&doc).expect("JSON") + "\n";
    std::fs::write(&out, text).expect("write fixture");
}
