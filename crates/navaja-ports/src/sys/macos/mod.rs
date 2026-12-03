//! macOS (roadmap M4 item 4): sockets from the kernel's `pcblist_n` lists,
//! attributed through libproc; processes from `sysctl KERN_PROC_PID`, libproc
//! and `KERN_PROCARGS2` (architecture §7).
//!
//! Every failure maps to the one [`Reason`] spike S4.1 recorded for it
//! (docs/spikes.md, S4.1): a refused read is `NeedsRoot`, a process that's
//! gone is `Exited`, the kernel is `Protected`, and anything else is
//! `QueryFailed`. A listener whose process can't be read, such as root's,
//! keeps its uid and takes its PID from `pcblist_n` (#82), or `NeedsRoot`
//! where the list can't name it.
//!
//! `signal` checks the start time, then sends the signal with `kill(2)`
//! (#88): macOS has no pidfd, so a PID reused between the two could still
//! be reached. The window is the time between two system calls.

mod ffi;
mod pcblist;
mod process;
mod signal;
mod sockets;

#[cfg(test)]
mod tests;

use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Reason, Signal, Signalled, Socket, SocketQuery,
};
use crate::platform::Platform;

use ffi::Errno;

/// The macOS [`Platform`].
#[derive(Debug, Default)]
pub struct MacosPlatform;

/// The reason for an OS error number.
fn reason_of(e: Errno) -> Reason {
    match e.0 {
        libc::EPERM | libc::EACCES => Reason::NeedsRoot,
        libc::ESRCH => Reason::Exited,
        _ => Reason::QueryFailed,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Platform for MacosPlatform {
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        let kernel = sockets::kernel(q)?;
        if kernel.is_empty() {
            return Ok(Vec::new());
        }
        let holders = sockets::holders()?;
        // Read the lists again only if some socket had no holder although
        // every process was readable (as root): still listed means the
        // kernel holds it, gone means its owner closed it meanwhile.
        let unheld = holders.refused.is_empty() && sockets::any_unheld(&kernel, &holders);
        let relisted = if unheld {
            sockets::kernel(q).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(sockets::attribute(&kernel, &holders, &|k| {
            relisted.iter().any(|r| r.same_socket(k))
        }))
    }

    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        let pids = ffi::all_pids().map_err(|e| PortsError {
            reason: reason_of(e),
            os_error: (e.0 != 0).then_some(e.0),
        })?;
        // A process that exits while we list is simply not in the table.
        let mut rows: Vec<_> = pids.into_iter().filter_map(process::row).collect();
        rows.sort_by_key(|r| r.pid);
        rows.dedup_by_key(|r| r.pid);
        Ok(ProcessTable {
            taken_ms: now_ms(),
            rows,
        })
    }

    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo {
        process::info(pid, detail)
    }

    /// Nothing yet: launchd jobs are not part of M4.
    fn findings(&self, _port: u16, _proto: Proto, _facts: &Facts) -> Vec<Finding> {
        Vec::new()
    }

    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
        signal::send(target, sig)
    }

    fn running(&self, target: ProcId) -> bool {
        signal::running(target)
    }
}

/// This process's effective uid ([`crate::sys::euid`]).
pub(crate) fn euid() -> u32 {
    ffi::euid()
}
