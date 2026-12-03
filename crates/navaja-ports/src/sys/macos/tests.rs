//! Parser tests on spike S4.2's `pcblist_n` records and on built buffers,
//! and live tests against this Mac's own sockets and processes (the CI
//! runner, macos-26).

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use super::MacosPlatform;
use super::ffi::{self, Errno, RawInSocket};
use super::pcblist::{self, KernelSocket};
use super::process::{procargs_reason, split_procargs};
use super::sockets::{Endpoint, Held, Holders, attribute, endpoint, listed};
use crate::model::{Detail, Family, Field, ProcessTable, Proto, Reason, SocketQuery};
use crate::platform::Platform;

const TCP_DUMP: &str = include_str!("../../../tests/fixtures/s4-2/darwin-arm64-tcp.hexdump.txt");
const UDP_DUMP: &str = include_str!("../../../tests/fixtures/s4-2/darwin-arm64-udp.hexdump.txt");
const INTEL_TCP_DUMP: &str =
    include_str!("../../../tests/fixtures/s4-2/darwin-x86_64-tcp.hexdump.txt");
const INTEL_UDP_DUMP: &str =
    include_str!("../../../tests/fixtures/s4-2/darwin-x86_64-udp.hexdump.txt");

/// One of S4.2's hex dumps, section by section: the `xinpgen`, then every
/// item as dumped (already padded to 8 bytes).
fn sections(dump: &str) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut header = Vec::new();
    let mut items: Vec<Vec<u8>> = Vec::new();
    let mut in_header = false;
    for line in dump.lines() {
        if line.starts_with("xinpgen") {
            in_header = true;
        } else if line.starts_with("socket ") {
            in_header = false;
            items.push(Vec::new());
        } else if let Some((_, hex)) = line.trim_start().split_once(": ")
            && line.starts_with("  ")
        {
            let bytes = hex
                .split_whitespace()
                .map(|b| u8::from_str_radix(b, 16).expect("hex byte"));
            match items.last_mut() {
                Some(item) if !in_header => item.extend(bytes),
                _ => header.extend(bytes),
            }
        }
    }
    assert!(!header.is_empty() && !items.is_empty(), "dump parsed");
    (header, items)
}

/// A `pcblist_n` list of `items` between the `xinpgen` and the same
/// `xinpgen` again as the trailer the kernel writes.
fn list_of(header: &[u8], items: &[Vec<u8>]) -> Vec<u8> {
    let mut list = header.to_vec();
    list.extend(items.concat());
    list.extend(header);
    list
}

/// Rebuilds a `pcblist_n` list from one of S4.2's hex dumps.
fn list_from_dump(dump: &str) -> Vec<u8> {
    let (header, items) = sections(dump);
    list_of(&header, &items)
}

/// The item kind (`XSO_SOCKET`) of an `xsocket_n`.
fn is_xsocket(item: &[u8]) -> bool {
    item.get(4..8) == Some(&[1u8, 0, 0, 0][..])
}

fn localhost(port: u16) -> Endpoint {
    Endpoint {
        family: Family::V4,
        addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port,
    }
}

fn kernel_socket(proto: Proto, port: u16, uid: u32, last_pid: u32) -> KernelSocket {
    KernelSocket {
        proto,
        local: localhost(port),
        uid,
        // The dumps zero the kernel's handles.
        so: 0,
        last_pid: Some(last_pid),
    }
}

// --- pcblist_n parsing --------------------------------------------------

#[test]
fn tcp_list_gives_listeners_with_their_uid_and_s4_2s_pids() {
    let list = list_from_dump(TCP_DUMP);
    let mut found = pcblist::parse(&list, Proto::Tcp, None).expect("S4.2's TCP records parse");
    found.sort_by_key(|k| k.local.port);
    assert_eq!(
        found,
        vec![
            kernel_socket(Proto::Tcp, 47201, 501, 1462),
            kernel_socket(Proto::Tcp, 47202, 0, 1471),
        ]
    );
}

#[test]
fn udp_list_gives_bound_sockets_with_their_uid_and_s4_2s_pids() {
    let list = list_from_dump(UDP_DUMP);
    let mut found = pcblist::parse(&list, Proto::Udp, None).expect("S4.2's UDP records parse");
    found.sort_by_key(|k| k.local.port);
    assert_eq!(
        found,
        vec![
            kernel_socket(Proto::Udp, 47203, 501, 1464),
            kernel_socket(Proto::Udp, 47204, 0, 1470),
        ]
    );
}

#[test]
fn intel_tcp_list_gives_listeners_with_their_uid_and_s4_2s_pids() {
    // S4.2's Intel half: macos-15-intel, macOS 15.7.9, x86_64.
    let list = list_from_dump(INTEL_TCP_DUMP);
    let mut found =
        pcblist::parse(&list, Proto::Tcp, None).expect("S4.2's Intel TCP records parse");
    found.sort_by_key(|k| k.local.port);
    assert_eq!(
        found,
        vec![
            kernel_socket(Proto::Tcp, 47201, 501, 1371),
            kernel_socket(Proto::Tcp, 47202, 0, 1379),
        ]
    );
}

#[test]
fn intel_udp_list_gives_bound_sockets_with_their_uid_and_s4_2s_pids() {
    let list = list_from_dump(INTEL_UDP_DUMP);
    let mut found =
        pcblist::parse(&list, Proto::Udp, None).expect("S4.2's Intel UDP records parse");
    found.sort_by_key(|k| k.local.port);
    assert_eq!(
        found,
        vec![
            kernel_socket(Proto::Udp, 47203, 501, 1373),
            kernel_socket(Proto::Udp, 47204, 0, 1380),
        ]
    );
}

#[test]
fn port_filter_keeps_one_port() {
    let list = list_from_dump(TCP_DUMP);
    assert_eq!(
        pcblist::parse(&list, Proto::Tcp, Some(47202)).expect("parses"),
        vec![kernel_socket(Proto::Tcp, 47202, 0, 1471)]
    );
    assert!(
        pcblist::parse(&list, Proto::Tcp, Some(1))
            .expect("parses")
            .is_empty()
    );
}

#[test]
fn a_list_it_does_not_recognise_is_an_error_not_a_guess() {
    let list = list_from_dump(TCP_DUMP);
    // No trailing xinpgen.
    assert!(pcblist::parse(&list[..list.len() - 24], Proto::Tcp, None).is_err());
    // An item that runs past the end.
    let mut long = list.clone();
    long[24] = 0xff;
    long[25] = 0xff;
    assert!(pcblist::parse(&long, Proto::Tcp, None).is_err());
    // An unknown item kind.
    let mut odd = list.clone();
    odd[28] = 0x40;
    assert!(pcblist::parse(&odd, Proto::Tcp, None).is_err());
    // Too short to hold even the header.
    assert!(pcblist::parse(&[0x18, 0, 0], Proto::Tcp, None).is_err());
    // An empty list is just the two xinpgens.
    let empty: Vec<u8> = [&list[..24], &list[..24]].concat();
    assert_eq!(pcblist::parse(&empty, Proto::Tcp, None), Ok(Vec::new()));
}

#[test]
fn a_record_without_a_pid_keeps_its_uid_and_no_pid() {
    let (header, items) = sections(TCP_DUMP);
    // Every xsocket_n cut to 68 bytes: the uid still fits, so_last_pid
    // doesn't. The cut keeps the 8-byte padding, so the walk still lines up.
    let short: Vec<Vec<u8>> = items
        .iter()
        .map(|item| {
            if is_xsocket(item) {
                let mut cut = item[..72].to_vec();
                cut[0] = 68;
                cut
            } else {
                item.clone()
            }
        })
        .collect();
    let mut found =
        pcblist::parse(&list_of(&header, &short), Proto::Tcp, None).expect("still parses");
    found.sort_by_key(|k| k.local.port);
    assert_eq!(
        found
            .iter()
            .map(|k| (k.local.port, k.uid, k.last_pid))
            .collect::<Vec<_>>(),
        vec![(47201, 501, None), (47202, 0, None)]
    );
    // A negative so_last_pid is no PID either.
    let odd: Vec<Vec<u8>> = items
        .iter()
        .map(|item| {
            let mut item = item.clone();
            if is_xsocket(&item) {
                item[68..72].copy_from_slice(&(-1i32).to_le_bytes());
            }
            item
        })
        .collect();
    let found = pcblist::parse(&list_of(&header, &odd), Proto::Tcp, None).expect("parses");
    assert!(found.iter().all(|k| k.last_pid.is_none()), "{found:?}");
    // Shorter than the uid: not a layout this module reads.
    let shorter: Vec<Vec<u8>> = items
        .iter()
        .map(|item| {
            if is_xsocket(item) {
                let mut cut = item[..64].to_vec();
                cut[0] = 64;
                cut
            } else {
                item.clone()
            }
        })
        .collect();
    assert!(pcblist::parse(&list_of(&header, &shorter), Proto::Tcp, None).is_err());
}

#[test]
fn endpoints_follow_the_version_flags() {
    let mut v4 = [0u8; 16];
    v4[12..].copy_from_slice(&[127, 0, 0, 1]);
    assert_eq!(endpoint(0x1, v4, 80), Some(localhost(80)));
    assert_eq!(
        endpoint(0x2, Ipv6Addr::LOCALHOST.octets(), 80),
        Some(Endpoint {
            family: Family::V6,
            addr: IpAddr::V6(Ipv6Addr::LOCALHOST),
            port: 80,
        })
    );
    // Open to both versions (`::` without IPV6_V6ONLY): IPv6, as on Linux.
    assert_eq!(
        endpoint(0x3, [0; 16], 80).map(|e| e.family),
        Some(Family::V6)
    );
    assert_eq!(endpoint(0, v4, 80), None);
}

#[test]
fn only_listeners_and_unconnected_udp_are_listed() {
    let mut laddr = [0u8; 16];
    laddr[12..].copy_from_slice(&[127, 0, 0, 1]);
    let raw = |protocol, tcp_state, fport: u16| RawInSocket {
        so: 7,
        protocol,
        tcp_state,
        vflag: 0x1,
        laddr,
        lport: 8080u16.to_be(),
        fport: fport.to_be(),
    };
    assert_eq!(
        listed(&raw(6, Some(1), 0)),
        Some((Proto::Tcp, localhost(8080)))
    );
    assert_eq!(listed(&raw(6, Some(4), 443)), None, "established");
    assert_eq!(
        listed(&raw(17, None, 0)),
        Some((Proto::Udp, localhost(8080)))
    );
    assert_eq!(listed(&raw(17, None, 53)), None, "connected UDP");
}

// --- attribution --------------------------------------------------------

fn held(pid: u32, port: u16, so: u64) -> Held {
    Held {
        pid,
        proto: Proto::Tcp,
        local: localhost(port),
        so,
    }
}

fn refused(pids: &[u32]) -> BTreeSet<u32> {
    pids.iter().copied().collect()
}

#[test]
fn unreadable_holder_gets_the_lists_pid() {
    let kernel = [kernel_socket(Proto::Tcp, 47202, 0, 1471)];
    let holders = Holders {
        held: Vec::new(),
        refused: refused(&[1, 1471]),
    };
    let sockets = attribute(&kernel, &holders, &|_| true);
    assert_eq!(sockets.len(), 1);
    assert_eq!(sockets[0].uid, Field::Value(0));
    assert_eq!(sockets[0].pid, Field::Value(1471));
    assert_eq!(sockets[0].local_port, 47202);
    assert_eq!(
        sockets[0].pid_reused,
        Field::Unavailable(Reason::NotSupported)
    );
}

#[test]
fn the_lists_pid_counts_only_for_a_process_that_may_hold_it() {
    let pid_of = |last_pid: Option<u32>| {
        let mut k = kernel_socket(Proto::Tcp, 47202, 0, 0);
        k.last_pid = last_pid;
        let holders = Holders {
            held: Vec::new(),
            refused: refused(&[0, 1, 1471]),
        };
        attribute(&[k], &holders, &|_| true)[0].pid.clone()
    };
    // Its last user exited, or its fds were read without this socket.
    assert_eq!(pid_of(Some(9999)), Field::Unavailable(Reason::NeedsRoot));
    // A socket the kernel made has no last user, even if PID 0 was refused.
    assert_eq!(pid_of(Some(0)), Field::Unavailable(Reason::NeedsRoot));
    // No PID in the record: never a guess.
    assert_eq!(pid_of(None), Field::Unavailable(Reason::NotSupported));
}

#[test]
fn a_record_without_a_pid_is_not_supported_never_a_wrong_pid() {
    let (header, items) = sections(UDP_DUMP);
    let short: Vec<Vec<u8>> = items
        .iter()
        .map(|item| {
            if is_xsocket(item) {
                let mut cut = item[..72].to_vec();
                cut[0] = 68;
                cut
            } else {
                item.clone()
            }
        })
        .collect();
    let kernel = pcblist::parse(&list_of(&header, &short), Proto::Udp, None).expect("still parses");
    let holders = Holders {
        held: Vec::new(),
        refused: refused(&[1462, 1464, 1470, 1471]),
    };
    let sockets = attribute(&kernel, &holders, &|_| true);
    assert_eq!(sockets.len(), 2);
    for s in &sockets {
        assert_eq!(s.pid, Field::Unavailable(Reason::NotSupported), "{s:?}");
    }
    assert_eq!(
        sockets.iter().map(|s| s.uid.clone()).collect::<Vec<_>>(),
        vec![Field::Value(501), Field::Value(0)]
    );
}

#[test]
fn unheld_socket_with_every_process_read_is_the_kernels_or_gone() {
    // As root nothing is refused, so the list's PID isn't needed.
    let kernel = [kernel_socket(Proto::Tcp, 2049, 0, 0)];
    let holders = Holders::default();
    assert_eq!(
        attribute(&kernel, &holders, &|_| true)[0].pid,
        Field::Unavailable(Reason::Protected)
    );
    assert_eq!(
        attribute(&kernel, &holders, &|_| false)[0].pid,
        Field::Unavailable(Reason::Exited)
    );
}

#[test]
fn shared_listener_gives_one_socket_per_holder() {
    let mut k = kernel_socket(Proto::Tcp, 8000, 501, 300);
    k.so = 42;
    let holders = Holders {
        held: vec![
            held(300, 8000, 42),
            held(200, 8000, 42),
            held(200, 8000, 42),
        ],
        refused: refused(&[1]),
    };
    let pids: Vec<_> = attribute(&[k], &holders, &|_| true)
        .iter()
        .map(|s| s.pid.clone())
        .collect();
    assert_eq!(pids, vec![Field::Value(200), Field::Value(300)]);
}

#[test]
fn the_kernels_handle_keeps_reuseport_sockets_apart() {
    let mut a = kernel_socket(Proto::Tcp, 8000, 501, 100);
    a.so = 1;
    let mut b = a;
    b.so = 2;
    let holders = Holders {
        held: vec![held(100, 8000, 1), held(200, 8000, 2), held(300, 9000, 1)],
        refused: BTreeSet::new(),
    };
    let sockets = attribute(&[a, b], &holders, &|_| true);
    let pids: Vec<_> = sockets.iter().map(|s| s.pid.clone()).collect();
    assert_eq!(pids, vec![Field::Value(100), Field::Value(200)]);
}

// --- process parsing ----------------------------------------------------

#[test]
fn procargs_split_after_the_exec_path_and_padding() {
    let mut raw = 3i32.to_ne_bytes().to_vec();
    raw.extend_from_slice(b"/usr/bin/python3\0\0\0\0python3\0\0-c\0PATH=/bin\0");
    assert_eq!(
        split_procargs(&raw),
        Some(vec!["python3".into(), String::new(), "-c".into()]),
        "empty arguments are kept, the environment is not read"
    );
    let mut bad = 1i32.to_ne_bytes().to_vec();
    bad.extend_from_slice(b"/bin/x\0\0x\xff\0");
    assert_eq!(split_procargs(&bad), Some(vec!["x\u{fffd}".into()]));
    assert_eq!(split_procargs(&[1, 0]), None);
    // pm2's process.title over `node server.js`: the title, then NULs.
    let mut titled = 2i32.to_ne_bytes().to_vec();
    titled.extend_from_slice(b"/usr/local/bin/node\0\0node /srv/server.js\0\0\0PATH=/bin\0");
    assert_eq!(
        split_procargs(&titled),
        Some(vec!["node /srv/server.js".into()]),
        "trailing empty arguments are dropped"
    );
}

#[test]
fn procargs_einval_for_another_user_needs_root() {
    let einval = Errno(libc::EINVAL);
    assert_eq!(procargs_reason(einval, 0, 501), Reason::NeedsRoot);
    assert_eq!(procargs_reason(einval, 501, 501), Reason::QueryFailed);
    assert_eq!(procargs_reason(einval, 501, 0), Reason::QueryFailed);
    assert_eq!(
        procargs_reason(Errno(libc::EPERM), 501, 501),
        Reason::NeedsRoot
    );
    assert_eq!(procargs_reason(Errno(libc::ESRCH), 0, 501), Reason::Exited);
}

#[test]
fn errno_comes_back_out_of_libprocs_message() {
    assert_eq!(
        ffi::errno_in("return code = 0, errno = 1, message = 'Operation not permitted'"),
        Errno(1)
    );
    assert_eq!(
        ffi::errno_in("return code = -1, errno = 3, message = 'No such process'"),
        Errno(3)
    );
    assert_eq!(ffi::errno_in("something else"), Errno(0));
}

// --- live, on this Mac --------------------------------------------------

fn own_pid() -> u32 {
    std::process::id()
}

fn query(tcp: bool, udp: bool, port: u16) -> SocketQuery {
    SocketQuery {
        tcp,
        udp,
        port: Some(port),
    }
}

fn own_sockets(proto: Proto, addr: IpAddr, port: u16) -> Vec<crate::model::Socket> {
    let q = query(proto == Proto::Tcp, proto == Proto::Udp, port);
    let sockets = MacosPlatform.sockets(&q).expect("sockets");
    sockets
        .into_iter()
        .filter(|s| s.proto == proto && s.local_addr == addr)
        .collect()
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test binds its own listeners to find them through sockets()"
)]
fn finds_own_tcp_listeners_with_own_pid() {
    let v4 = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = v4.local_addr().expect("local addr").port();
    let own = own_sockets(Proto::Tcp, IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0].pid, Field::Value(own_pid()));
    assert_eq!(own[0].uid, Field::Value(ffi::euid()));
    assert_eq!(own[0].family, Family::V4);
    assert!(
        MacosPlatform
            .sockets(&query(false, true, port))
            .expect("sockets")
            .iter()
            .all(|s| s.proto == Proto::Udp),
        "TCP only when asked"
    );

    let v6 = std::net::TcpListener::bind("[::1]:0").expect("bind ::1");
    let port = v6.local_addr().expect("local addr").port();
    let own = own_sockets(Proto::Tcp, IpAddr::V6(Ipv6Addr::LOCALHOST), port);
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0].pid, Field::Value(own_pid()));
    assert_eq!(own[0].family, Family::V6);
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test binds its own sockets to find them through sockets()"
)]
fn finds_own_udp_sockets_with_own_pid() {
    let v4 = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
    let port = v4.local_addr().expect("local addr").port();
    assert!(
        MacosPlatform
            .sockets(&query(true, false, port))
            .expect("sockets")
            .iter()
            .all(|s| s.proto != Proto::Udp),
        "UDP only when asked"
    );
    let own = own_sockets(Proto::Udp, IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0].pid, Field::Value(own_pid()));
    assert_eq!(own[0].uid, Field::Value(ffi::euid()));

    let v6 = std::net::UdpSocket::bind("[::1]:0").expect("bind ::1");
    let port = v6.local_addr().expect("local addr").port();
    let own = own_sockets(Proto::Udp, IpAddr::V6(Ipv6Addr::LOCALHOST), port);
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0].pid, Field::Value(own_pid()));
    assert_eq!(own[0].family, Family::V6);
}

/// A TCP and a UDP listener on 127.0.0.1 run by root through passwordless
/// `sudo`, as the macOS runner allows; `None` where sudo asks for a password.
struct RootListener {
    child: std::process::Child,
    pid: u32,
    tcp: u16,
    udp: u16,
}

const LISTENER: &str = "import os, socket, sys
t = socket.socket(); t.bind(('127.0.0.1', 0)); t.listen()
u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); u.bind(('127.0.0.1', 0))
print(os.getpid(), t.getsockname()[1], u.getsockname()[1], flush=True)
sys.stdin.read()";

impl RootListener {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts root's listener through sudo, as S4.1 and S4.2 did"
    )]
    fn start() -> Option<Self> {
        use std::io::BufRead;
        use std::process::{Command, Stdio};

        let sudo_ok = Command::new("sudo")
            .args(["-n", "true"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !sudo_ok {
            return None;
        }
        let mut child = Command::new("sudo")
            .args(["-n", "python3", "-c", LISTENER])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take()?)
            .read_line(&mut line)
            .ok()?;
        let mut parts = line.split_whitespace().map(str::parse::<u32>);
        let (Some(Ok(pid)), Some(Ok(tcp)), Some(Ok(udp))) =
            (parts.next(), parts.next(), parts.next())
        else {
            panic!("the root listener said {line:?}");
        };
        Some(Self {
            child,
            pid,
            tcp: u16::try_from(tcp).expect("port"),
            udp: u16::try_from(udp).expect("port"),
        })
    }
}

impl Drop for RootListener {
    fn drop(&mut self) {
        // Closing its stdin ends the listener.
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

#[test]
fn root_listeners_are_listed_with_uid_and_pid() {
    let Some(root) = RootListener::start() else {
        return;
    };
    for (proto, port) in [(Proto::Tcp, root.tcp), (Proto::Udp, root.udp)] {
        let found = own_sockets(proto, IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        assert_eq!(found.len(), 1, "{proto:?} {port}: {found:?}");
        assert_eq!(found[0].uid, Field::Value(0), "{found:?}");
        // With root through libproc; without it through pcblist_n (#82).
        assert_eq!(found[0].pid, Field::Value(root.pid), "{found:?}");
    }
    // Root's process itself: S4.1's macOS root row.
    let info = MacosPlatform.process(root.pid, Detail::Why);
    assert!(info.started_ms.value().is_some(), "{info:?}");
    assert_eq!(info.user, Field::Value("root".into()));
    assert!(info.exe.value().is_some(), "{info:?}");
    if ffi::euid() != 0 {
        assert_eq!(info.cmdline, Field::Unavailable(Reason::NeedsRoot));
        assert_eq!(info.cwd, Some(Field::Unavailable(Reason::NeedsRoot)));
    }
}

fn canonical(path: &str) -> std::path::PathBuf {
    Path::new(path)
        .canonicalize()
        .unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn own_process_reads_every_field() {
    let pid = own_pid();
    let info = MacosPlatform.process(pid, Detail::Why);
    let exe = std::env::current_exe().expect("current exe");
    assert_eq!(
        canonical(info.exe.value().expect("exe")),
        exe.canonicalize().expect("canonical exe")
    );
    assert_eq!(
        info.name.value().map(String::as_str),
        exe.file_name().and_then(|n| n.to_str())
    );
    let cwd = std::env::current_dir().expect("current dir");
    let got = info.cwd.as_ref().and_then(Field::value).expect("cwd");
    assert_eq!(canonical(got), cwd.canonicalize().expect("canonical cwd"));
    let args: Vec<String> = std::env::args().collect();
    assert_eq!(info.cmdline, Field::Value(args));
    let user = info.user.value().expect("user");
    assert!(!user.is_empty() && user.parse::<u32>().is_err(), "{user}");

    let table = MacosPlatform.process_table().expect("process table");
    assert_no_blank(&table);
    let row = table.get(pid).expect("own row");
    assert_eq!(
        row.started_ms, info.started_ms,
        "the table and details agree"
    );
    assert_eq!(
        canonical(row.image.value().expect("image")),
        exe.canonicalize().expect("canonical exe")
    );

    let basic = MacosPlatform.process(pid, Detail::Basic);
    assert_eq!(basic.cwd, None, "no working directory unless asked");
}

fn assert_no_blank(table: &ProcessTable) {
    assert!(table.rows.len() > 1, "{} rows", table.rows.len());
    for row in &table.rows {
        if let Field::Value(image) = &row.image {
            assert!(!image.is_empty(), "pid {} has a blank image", row.pid);
        }
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `ps`'s parent and start time (`lstart`, to the second, in UTC) for `pid`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test compares with what ps reports, as #81 asks"
)]
fn ps_parent_and_start(pid: u32) -> (u32, i64) {
    let out = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-o", "lstart=", "-p", &pid.to_string()])
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .output()
        .expect("ps");
    let text = String::from_utf8(out.stdout).expect("ps output");
    // "  1234 Thu Dec  3 07:10:00 2026"
    let t: Vec<&str> = text.split_whitespace().collect();
    let [ppid, _weekday, month, day, hms, year] = t[..] else {
        panic!("ps said {text:?}");
    };
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|&m| m == month)
    .expect("month") as i64
        + 1;
    let hms: Vec<i64> = hms.split(':').map(|n| n.parse().expect("time")).collect();
    let days = days_from_civil(
        year.parse().expect("year"),
        month,
        day.parse().expect("day"),
    );
    (
        ppid.parse().expect("ppid"),
        days * 86_400 + hms[0] * 3600 + hms[1] * 60 + hms[2],
    )
}

#[test]
fn parent_and_start_time_match_ps() {
    let pid = own_pid();
    let table = MacosPlatform.process_table().expect("process table");
    let row = table.get(pid).expect("own row");
    let (ppid, started_sec) = ps_parent_and_start(pid);
    assert_eq!(row.ppid, Some(ppid));
    let started_ms = *row.started_ms.value().expect("start time");
    assert_eq!(started_ms.div_euclid(1000), started_sec, "{started_ms}");
    assert!(
        started_ms <= table.taken_ms && table.taken_ms - started_ms < 24 * 3600 * 1000,
        "started {started_ms}, table taken {}",
        table.taken_ms
    );
}

#[test]
fn start_time_is_stable_between_snapshots() {
    let first = MacosPlatform.process_table().expect("first");
    let second = MacosPlatform.process_table().expect("second");
    let row = |t: &ProcessTable| t.get(own_pid()).and_then(|r| r.id());
    assert!(row(&first).is_some());
    assert_eq!(row(&first), row(&second));
}

#[test]
fn launchd_gives_s4_1s_reasons() {
    // PID 1, launchd, is root's.
    let info = MacosPlatform.process(1, Detail::Why);
    assert!(info.started_ms.value().is_some(), "{info:?}");
    assert_eq!(info.user, Field::Value("root".into()));
    assert_eq!(info.name, Field::Value("launchd".into()));
    if ffi::euid() != 0 {
        assert_eq!(info.cmdline, Field::Unavailable(Reason::NeedsRoot));
        assert_eq!(info.cwd, Some(Field::Unavailable(Reason::NeedsRoot)));
    } else {
        assert!(info.cmdline.value().is_some(), "{info:?}");
    }
    // kernel_task, where KERN_PROC_PID answers for PID 0.
    let kernel = MacosPlatform.process(0, Detail::Why);
    if kernel.started_ms.value().is_some() {
        assert_eq!(kernel.cmdline, Field::Unavailable(Reason::Protected));
        assert_eq!(kernel.cwd, Some(Field::Unavailable(Reason::Protected)));
    }
}

#[test]
fn a_pid_that_is_gone_is_exited() {
    // macOS PIDs stay below PID_MAX, 99999.
    let info = MacosPlatform.process(100_000, Detail::Why);
    assert_eq!(
        info,
        crate::model::ProcessInfo::unavailable(100_000, Detail::Why, Reason::Exited)
    );
    assert_eq!(
        MacosPlatform.process(u32::MAX, Detail::Basic).user,
        Field::Unavailable(Reason::Exited)
    );
}

#[test]
fn every_socket_field_is_a_value_or_a_reason() {
    let q = SocketQuery {
        tcp: true,
        udp: true,
        port: None,
    };
    let sockets = MacosPlatform.sockets(&q).expect("sockets");
    assert!(!sockets.is_empty(), "a Mac always has some listener");
    for s in &sockets {
        assert!(s.uid.value().is_some(), "{s:?}");
        assert!(s.local_port != 0, "{s:?}");
    }
    let mut pids: Vec<u32> = sockets
        .iter()
        .filter_map(|s| s.pid.value().copied())
        .collect();
    pids.sort_unstable();
    pids.dedup();
    for pid in pids {
        let info = MacosPlatform.process(pid, Detail::Why);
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
