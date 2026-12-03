//! Sockets from `/proc/net/{tcp,tcp6,udp,udp6}`, attributed to PIDs through
//! the socket inodes in each `/proc/<pid>/fd`.
//!
//! The tables are readable by everyone and carry each socket's uid, but a
//! process's `fd` directory only by its owner (or root). A socket whose owner
//! can't be found keeps its uid, with its PID `NeedsRoot` (spike S4.1).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;

use procfs::net::{TcpNetEntries, TcpState, UdpNetEntries};
use procfs::process::FDTarget;
use procfs::{FromBufReadSI, ProcError, SystemInfo};

use super::reason_of;
use crate::model::{Family, Field, PortsError, Proto, Reason, Socket, SocketQuery};

/// One row of a socket table that the query wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Entry {
    pub proto: Proto,
    pub local: SocketAddr,
    pub uid: u32,
    pub inode: u64,
}

/// One of the four tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Table {
    Tcp,
    Tcp6,
    Udp,
    Udp6,
}

impl Table {
    fn path(self) -> &'static str {
        match self {
            Self::Tcp => "/proc/net/tcp",
            Self::Tcp6 => "/proc/net/tcp6",
            Self::Udp => "/proc/net/udp",
            Self::Udp6 => "/proc/net/udp6",
        }
    }

    fn proto(self) -> Proto {
        match self {
            Self::Tcp | Self::Tcp6 => Proto::Tcp,
            Self::Udp | Self::Udp6 => Proto::Udp,
        }
    }

    /// The tables `q` asks for.
    pub(super) fn wanted(q: &SocketQuery) -> Vec<Self> {
        [Self::Tcp, Self::Tcp6, Self::Udp, Self::Udp6]
            .into_iter()
            .filter(|t| q.wants(t.proto()))
            .collect()
    }
}

/// The rows of `text` (one table's contents) that `q` wants: TCP listeners,
/// and UDP sockets that are bound but not connected. A connected UDP socket
/// is a client's, on a port the kernel picked, so it holds no port anyone
/// would look for.
pub(super) fn parse(
    table: Table,
    text: &[u8],
    q: &SocketQuery,
    si: &SystemInfo,
) -> Result<Vec<Entry>, ProcError> {
    let rows: Vec<Entry> = match table.proto() {
        Proto::Tcp => TcpNetEntries::from_buf_read(text, si)?
            .0
            .into_iter()
            .filter(|e| e.state == TcpState::Listen)
            .map(|e| Entry {
                proto: Proto::Tcp,
                local: e.local_address,
                uid: e.uid,
                inode: e.inode,
            })
            .collect(),
        Proto::Udp => UdpNetEntries::from_buf_read(text, si)?
            .0
            .into_iter()
            .filter(|e| e.remote_address.port() == 0)
            .map(|e| Entry {
                proto: Proto::Udp,
                local: e.local_address,
                uid: e.uid,
                inode: e.inode,
            })
            .collect(),
    };
    Ok(rows
        .into_iter()
        .filter(|e| e.local.port() != 0 && q.port.is_none_or(|p| p == e.local.port()))
        .collect())
}

/// Reads one table. A missing table (IPv6 disabled, or UDP not built in) is
/// empty, not an error.
pub(super) fn read(table: Table, q: &SocketQuery) -> Result<Vec<Entry>, PortsError> {
    let text = match std::fs::read(table.path()) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(PortsError {
                reason: super::io_reason(&e),
                os_error: e.raw_os_error(),
            });
        }
    };
    parse(table, &text, q, procfs::current_system_info()).map_err(|e| PortsError {
        reason: Reason::QueryFailed,
        os_error: match &e {
            ProcError::Io(io, _) => io.raw_os_error(),
            _ => None,
        },
    })
}

/// Who holds which socket inodes, from every `/proc/<pid>/fd` this process
/// could read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Owners {
    /// Inode to the PIDs holding it, in PID order.
    pub by_inode: HashMap<u64, Vec<u32>>,
    /// Whether any `fd` directory was refused, so a missing owner may be one
    /// we weren't allowed to see.
    pub refused: bool,
}

/// Scans every process's `fd` directory for the inodes in `wanted`.
pub(super) fn owners(wanted: &HashSet<u64>) -> Result<Owners, PortsError> {
    let mut found = Owners::default();
    let all = procfs::process::all_processes().map_err(|e| PortsError {
        reason: reason_of(&e),
        os_error: None,
    })?;
    for process in all {
        let Ok(process) = process else { continue };
        let Ok(pid) = u32::try_from(process.pid()) else {
            continue;
        };
        let fds = match process.fd() {
            Ok(fds) => fds,
            Err(e) => {
                found.refused |= reason_of(&e) == Reason::NeedsRoot;
                continue;
            }
        };
        for fd in fds {
            match fd {
                Ok(fd) => {
                    if let FDTarget::Socket(inode) = fd.target
                        && wanted.contains(&inode)
                    {
                        let pids = found.by_inode.entry(inode).or_default();
                        if !pids.contains(&pid) {
                            pids.push(pid);
                        }
                    }
                }
                Err(e) => found.refused |= reason_of(&e) == Reason::NeedsRoot,
            }
        }
    }
    for pids in found.by_inode.values_mut() {
        pids.sort_unstable();
    }
    Ok(found)
}

/// Turns table rows into sockets, one per process holding each (a forked
/// server's workers share their parent's listener).
///
/// A row with no holder is, in order:
/// - inode 0: the kernel's own socket (`Protected`);
/// - `NeedsRoot` when some `fd` directory was refused, as spike S4.1 found
///   for root's and other users' processes;
/// - `Protected` when every `fd` directory was read and the socket is still
///   listed (`still_listed`): no process holds it, so the kernel does;
/// - `Exited` otherwise: its owner closed it while we looked.
pub(super) fn attribute(
    entries: &[Entry],
    owners: &Owners,
    still_listed: &dyn Fn(&Entry) -> bool,
) -> Vec<Socket> {
    let mut sockets = Vec::new();
    for e in entries {
        let socket = |pid: Field<u32>| Socket {
            proto: e.proto,
            family: match e.local {
                SocketAddr::V4(_) => Family::V4,
                SocketAddr::V6(_) => Family::V6,
            },
            local_addr: e.local.ip(),
            local_port: e.local.port(),
            pid,
            uid: Field::Value(e.uid),
            created_ms: Field::Unavailable(Reason::NotSupported),
            pid_reused: Field::Unavailable(Reason::NotSupported),
        };
        match owners.by_inode.get(&e.inode) {
            Some(pids) if e.inode != 0 => {
                sockets.extend(pids.iter().map(|&pid| socket(Field::Value(pid))));
            }
            _ => {
                let reason = if e.inode == 0 {
                    Reason::Protected
                } else if owners.refused {
                    Reason::NeedsRoot
                } else if still_listed(e) {
                    Reason::Protected
                } else {
                    Reason::Exited
                };
                sockets.push(socket(Field::Unavailable(reason)));
            }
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
