//! Sockets from the kernel's lists (`pcblist_n`), attributed to PIDs through
//! each process's socket fds (libproc `PROC_PIDLISTFDS` and
//! `PROC_PIDFDSOCKETINFO`).
//!
//! The lists are readable by everyone and carry each socket's uid and the
//! PID of the last process to use it, but macOS lists a process's fds only
//! to its owner (or root). A socket whose holder libproc can't find takes
//! the list's PID when that process is one whose fds were refused, so it may
//! hold the socket (spike S4.2, #82); otherwise it keeps its uid with its PID
//! `NeedsRoot` (S4.1), or `NotSupported` where the record had no PID to read.

use std::collections::BTreeSet;
use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::ffi::{self, Errno, RawInSocket};
use super::pcblist::{self, KernelSocket};
use super::reason_of;
use crate::model::{Family, Field, PortsError, Proto, Reason, Socket, SocketQuery};

/// `INP_IPV4` and `INP_IPV6` in `inp_vflag` (`insi_vflag` in libproc).
const INP_IPV4: u8 = 0x1;
const INP_IPV6: u8 = 0x2;
/// `IPPROTO_TCP`, `IPPROTO_UDP`.
const IPPROTO_TCP: i32 = 6;
const IPPROTO_UDP: i32 = 17;
/// `TSI_S_LISTEN` in `tcpsi_state`.
const TSI_S_LISTEN: i32 = 1;

/// A local address and port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Endpoint {
    pub family: Family,
    pub addr: IpAddr,
    pub port: u16,
}

/// The local endpoint from an inpcb's version flags and address union, as
/// both `pcblist_n` and libproc give them. A socket open to both versions
/// (an IPv6 socket bound to `::` without `IPV6_V6ONLY`) is IPv6, as on
/// Linux.
pub(super) fn endpoint(vflag: u8, laddr: [u8; 16], port: u16) -> Option<Endpoint> {
    if vflag & INP_IPV6 != 0 {
        Some(Endpoint {
            family: Family::V6,
            addr: IpAddr::V6(Ipv6Addr::from(laddr)),
            port,
        })
    } else if vflag & INP_IPV4 != 0 {
        let [.., a, b, c, d] = laddr;
        Some(Endpoint {
            family: Family::V4,
            addr: IpAddr::V4(Ipv4Addr::new(a, b, c, d)),
            port,
        })
    } else {
        None
    }
}

fn list_name(proto: Proto) -> &'static CStr {
    match proto {
        Proto::Tcp => c"net.inet.tcp.pcblist_n",
        Proto::Udp => c"net.inet.udp.pcblist_n",
    }
}

fn query_error(e: Errno) -> PortsError {
    PortsError {
        reason: reason_of(e),
        os_error: (e.0 != 0).then_some(e.0),
    }
}

/// The kernel's sockets that `q` asks for.
pub(super) fn kernel(q: &SocketQuery) -> Result<Vec<KernelSocket>, PortsError> {
    let mut all = Vec::new();
    for proto in [Proto::Tcp, Proto::Udp] {
        if !q.wants(proto) {
            continue;
        }
        let raw = ffi::sysctl_by_name(list_name(proto)).map_err(query_error)?;
        // A list this module can't read would hide every listener it can't
        // attribute, so it fails the query instead of answering with less.
        all.extend(pcblist::parse(&raw, proto, q.port).map_err(|_| PortsError {
            reason: Reason::QueryFailed,
            os_error: None,
        })?);
    }
    Ok(all)
}

/// A socket fd that libproc showed in a process this one may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Held {
    pub pid: u32,
    pub proto: Proto,
    pub local: Endpoint,
    pub so: u64,
}

/// The sockets of every process this one could read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Holders {
    pub held: Vec<Held>,
    /// The processes whose fds were refused, so a missing holder may be one
    /// of them.
    pub refused: BTreeSet<u32>,
}

/// What a socket fd holds, if it is one `sockets` lists: a TCP listener, or
/// a UDP socket that is bound and not connected.
pub(super) fn listed(raw: &RawInSocket) -> Option<(Proto, Endpoint)> {
    let proto = match raw.protocol {
        IPPROTO_TCP if raw.tcp_state == Some(TSI_S_LISTEN) => Proto::Tcp,
        IPPROTO_UDP if raw.fport == 0 => Proto::Udp,
        _ => return None,
    };
    let local = endpoint(raw.vflag, raw.laddr, u16::from_be(raw.lport))?;
    (local.port != 0).then_some((proto, local))
}

/// Walks every process's socket fds.
pub(super) fn holders() -> Result<Holders, PortsError> {
    let mut found = Holders::default();
    for pid in ffi::all_pids().map_err(query_error)? {
        let fds = match ffi::socket_fds(pid) {
            Ok(fds) => fds,
            Err(e) => {
                if reason_of(e) == Reason::NeedsRoot {
                    found.refused.insert(pid);
                }
                continue;
            }
        };
        for fd in fds {
            match ffi::in_socket(pid, fd) {
                Ok(Some(raw)) => {
                    if let Some((proto, local)) = listed(&raw) {
                        found.held.push(Held {
                            pid,
                            proto,
                            local,
                            so: raw.so,
                        });
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    if reason_of(e) == Reason::NeedsRoot {
                        found.refused.insert(pid);
                    }
                }
            }
        }
    }
    Ok(found)
}

/// Whether `held` is the fd of kernel socket `k`. The kernel's handle
/// decides when both sides have one, so two sockets on one port
/// (`SO_REUSEPORT`) keep their own holders; the endpoint must match too.
fn holds(held: &Held, k: &KernelSocket) -> bool {
    held.proto == k.proto && held.local == k.local && (held.so == k.so || held.so == 0 || k.so == 0)
}

/// Whether some socket in `kernel` has no holder in `holders`.
pub(super) fn any_unheld(kernel: &[KernelSocket], holders: &Holders) -> bool {
    kernel
        .iter()
        .any(|k| !holders.held.iter().any(|h| holds(h, k)))
}

/// Turns the kernel's sockets into [`Socket`]s, one per process holding
/// each (a forked server's workers share their parent's listener).
///
/// A socket with no holder is, in order:
/// - when some process's fds were refused, as spike S4.1 found for root's
///   and other users' processes: the list's `so_last_pid` if it names one of
///   those processes (S4.2), `NotSupported` if the record had no PID to
///   read, and `NeedsRoot` otherwise (the kernel's socket, PID 0, or a last
///   user that has exited or whose fds were read without it);
/// - `Protected` when every process was read and the socket is still listed
///   (`still_listed`): no process holds it, so the kernel does;
/// - `Exited` otherwise: its owner closed it while we looked.
pub(super) fn attribute(
    kernel: &[KernelSocket],
    holders: &Holders,
    still_listed: &dyn Fn(&KernelSocket) -> bool,
) -> Vec<Socket> {
    let mut sockets = Vec::new();
    for k in kernel {
        let socket = |pid: Field<u32>| Socket {
            proto: k.proto,
            family: k.local.family,
            local_addr: k.local.addr,
            local_port: k.local.port,
            pid,
            uid: Field::Value(k.uid),
            created_ms: Field::Unavailable(Reason::NotSupported),
            pid_reused: Field::Unavailable(Reason::NotSupported),
        };
        let mut pids: Vec<u32> = holders
            .held
            .iter()
            .filter(|h| holds(h, k))
            .map(|h| h.pid)
            .collect();
        pids.sort_unstable();
        pids.dedup();
        if pids.is_empty() {
            let reason = if !holders.refused.is_empty() {
                match k.last_pid {
                    Some(pid) if pid != 0 && holders.refused.contains(&pid) => {
                        sockets.push(socket(Field::Value(pid)));
                        continue;
                    }
                    None => Reason::NotSupported,
                    Some(_) => Reason::NeedsRoot,
                }
            } else if still_listed(k) {
                Reason::Protected
            } else {
                Reason::Exited
            };
            sockets.push(socket(Field::Unavailable(reason)));
        } else {
            sockets.extend(pids.into_iter().map(|pid| socket(Field::Value(pid))));
        }
    }
    sockets.sort_by(|a, b| {
        (
            a.local_port,
            proto_key(a.proto),
            a.local_addr,
            pid_key(&a.pid),
        )
            .cmp(&(
                b.local_port,
                proto_key(b.proto),
                b.local_addr,
                pid_key(&b.pid),
            ))
    });
    sockets
}

fn proto_key(p: Proto) -> u8 {
    match p {
        Proto::Tcp => 0,
        Proto::Udp => 1,
    }
}

fn pid_key(pid: &Field<u32>) -> u32 {
    pid.value().copied().unwrap_or(u32::MAX)
}
