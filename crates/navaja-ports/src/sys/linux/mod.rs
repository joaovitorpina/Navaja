//! Linux (roadmap M4 item 2): sockets from `/proc/net` and fd inodes,
//! processes from `/proc/<pid>`, systemd units from cgroups (architecture §7).
//!
//! Every failure maps to the one [`Reason`] spike S4.1 recorded for it
//! (docs/spikes.md, S4.1): a refused read is `NeedsRoot`, a process that's
//! gone is `Exited`, a kernel thread is `Protected`, and anything else is
//! `QueryFailed`. `signal` is still a stub until #88.

mod cgroup;
mod ffi;
mod process;
mod sockets;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use procfs::ProcError;

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Reason, Signal, Signalled, Socket, SocketQuery,
};
use crate::platform::Platform;

use sockets::Table;

/// The Linux [`Platform`].
#[derive(Debug, Default)]
pub struct LinuxPlatform;

/// The reason for an I/O error on a `/proc` file.
fn io_reason(e: &std::io::Error) -> Reason {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => Reason::NeedsRoot,
        std::io::ErrorKind::NotFound => Reason::Exited,
        _ if e.raw_os_error() == Some(libc::ESRCH) => Reason::Exited,
        _ => Reason::QueryFailed,
    }
}

/// The reason for a procfs error.
fn reason_of(e: &ProcError) -> Reason {
    match e {
        ProcError::PermissionDenied(_) => Reason::NeedsRoot,
        ProcError::NotFound(_) => Reason::Exited,
        ProcError::Io(io, _) => io_reason(io),
        _ => Reason::QueryFailed,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Platform for LinuxPlatform {
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        let tables = Table::wanted(q);
        let mut entries = Vec::new();
        for &table in &tables {
            entries.extend(sockets::read(table, q)?);
        }
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let wanted: HashSet<u64> = entries
            .iter()
            .map(|e| e.inode)
            .filter(|&i| i != 0)
            .collect();
        let owners = sockets::owners(&wanted)?;
        // Read the tables again only if some socket had no holder although
        // every fd directory was readable: still listed means the kernel
        // holds it, gone means its owner closed it meanwhile.
        let unheld = !owners.refused
            && entries
                .iter()
                .any(|e| e.inode != 0 && !owners.by_inode.contains_key(&e.inode));
        let relisted: HashSet<u64> = if unheld {
            tables
                .iter()
                .filter_map(|&t| sockets::read(t, q).ok())
                .flatten()
                .map(|e| e.inode)
                .collect()
        } else {
            HashSet::new()
        };
        Ok(sockets::attribute(&entries, &owners, &|e| {
            relisted.contains(&e.inode)
        }))
    }

    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        let all = procfs::process::all_processes().map_err(|e| PortsError {
            reason: reason_of(&e),
            os_error: None,
        })?;
        let mut rows = Vec::new();
        for p in all {
            // A process that exits while we list is simply not in the table.
            let Ok(p) = p else { continue };
            let Ok(pid) = u32::try_from(p.pid()) else {
                continue;
            };
            let Ok(stat) = p.stat() else { continue };
            rows.push(process::row(&p, &stat, pid));
        }
        rows.sort_by_key(|r| r.pid);
        Ok(ProcessTable {
            taken_ms: now_ms(),
            rows,
        })
    }

    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo {
        process::info(pid, detail)
    }

    /// The systemd unit of each process holding a socket on `port`, and of
    /// each of their ancestors along the parent chain
    /// ([`walk`](crate::gather::walk)). `explain` compares a holder's unit
    /// with its parent's: the unit is the fix only when the holder heads it
    /// (spike S4.3a, ADR 0007).
    fn findings(&self, port: u16, proto: Proto, facts: &Facts) -> Vec<Finding> {
        let mut pids: Vec<u32> = Vec::new();
        for holder in facts
            .sockets
            .iter()
            .filter(|s| s.local_port == port && s.proto == proto)
            .filter_map(|s| s.pid.value().copied())
        {
            for pid in crate::gather::walk(&facts.table, holder).0 {
                if !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        pids.into_iter()
            .filter_map(|pid| {
                let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
                let (unit, scope) = cgroup::unit_from_cgroup(&text)?;
                Some(Finding::SystemdUnit { pid, unit, scope })
            })
            .collect()
    }

    fn signal(&self, _target: ProcId, _sig: Signal) -> Result<Signalled, KillError> {
        Err(KillError::Unavailable {
            reason: Reason::NotSupported,
        })
    }
}
