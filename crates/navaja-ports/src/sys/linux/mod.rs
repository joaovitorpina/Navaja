//! Linux (roadmap M4 item 2): sockets from `/proc/net` and fd inodes,
//! processes from `/proc/<pid>`, systemd units from cgroups (architecture §7).
//!
//! Every failure maps to the one [`Reason`] spike S4.1 recorded for it
//! (docs/spikes.md, S4.1): a refused read is `NeedsRoot`, a process that's
//! gone is `Exited`, a kernel thread is `Protected`, and anything else is
//! `QueryFailed`.
//!
//! `signal` pins the process with a pidfd before it checks the start time,
//! so the signal can't reach a later process given the same PID (#88).

mod cgroup;
mod ffi;
mod process;
mod signal;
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
    ///
    /// Each finding says whether its process heads the unit: no other
    /// process in the unit's cgroup started before it. On the CI runner,
    /// pm2's daemon runs in the runner's agent unit with PID 1 as its parent
    /// (spike S4.3a), so a parent outside the unit doesn't show that a
    /// process heads it.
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
                let found = cgroup::unit_cgroup(&text)?;
                let heads = heads_unit(pid, &found);
                Some(Finding::SystemdUnit {
                    pid,
                    unit: found.unit,
                    scope: found.scope,
                    heads,
                })
            })
            .collect()
    }

    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
        signal::send(target, sig)
    }

    fn running(&self, target: ProcId) -> bool {
        signal::running(target)
    }
}

/// The most processes [`heads_unit`] reads from a unit's cgroups. A unit
/// with more, a desktop session's, is taken as not headed by the process.
const UNIT_MEMBERS_MAX: usize = 4096;

/// Whether no other process in the unit started before `pid`: the unit's
/// cgroup and every cgroup below it, read from the cgroup file system.
/// `false` when the unit's processes or start times can't be read, so a
/// unit is never the fix by default.
fn heads_unit(pid: u32, found: &cgroup::UnitCgroup) -> bool {
    let start = |p: u32| {
        i32::try_from(p)
            .ok()
            .and_then(|p| procfs::process::Process::new(p).ok())
            .and_then(|p| p.stat().ok())
            .map(|s| s.starttime)
    };
    let Some(own) = start(pid) else { return false };
    let Some(members) = cgroup::mounts(found.unified).iter().find_map(|mount| {
        unit_members(&std::path::Path::new(mount).join(found.path.trim_start_matches('/')))
    }) else {
        return false;
    };
    members.contains(&pid)
        && !members
            .iter()
            .any(|&m| m != pid && start(m).is_some_and(|s| s < own))
}

/// The PIDs in a cgroup and the cgroups below it, or `None` when the cgroup
/// can't be read or holds more than [`UNIT_MEMBERS_MAX`].
fn unit_members(dir: &std::path::Path) -> Option<Vec<u32>> {
    let mut pids = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let procs = std::fs::read_to_string(dir.join("cgroup.procs")).ok()?;
        pids.extend(procs.lines().filter_map(|l| l.trim().parse::<u32>().ok()));
        if pids.len() > UNIT_MEMBERS_MAX {
            return None;
        }
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(entry.path());
            }
        }
    }
    Some(pids)
}

/// This process's effective uid ([`crate::sys::euid`]).
pub(crate) fn euid() -> u32 {
    ffi::euid()
}
