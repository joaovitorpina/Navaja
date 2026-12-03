//! Windows (roadmap M4 item 3): sockets from the owner-module tables with
//! their `liCreateTimestamp`, processes from a Toolhelp snapshot, owner
//! verification (architecture §7, Reused PIDs), command lines, and the
//! working directory from the PEB for `why` (WOW64 included).
//!
//! Every failure maps to the one [`Reason`] spike S4.1 recorded for it
//! (docs/spikes.md, S4.1): `ERROR_ACCESS_DENIED` is `Protected` for a
//! protected process or when Navaja already runs elevated, and
//! `NeedsElevation` otherwise (unelevated, a PPL can't be told from SYSTEM);
//! a PID that's gone (`ERROR_INVALID_PARAMETER`) is `Exited`; anything else
//! is `QueryFailed`. A process with no command line or working directory
//! gives a reason, never an empty string.
//!
//! `signal` opens the process, checks its start time on that handle, and
//! ends it through the same handle with `TerminateProcess` (#88): a handle
//! keeps naming its process, so a PID reused meanwhile can't be reached.

mod args;
mod ffi;
mod peb;
mod process;
mod signal;
mod sockets;

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod tests;

use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER};

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Reason, Signal, Signalled, Socket, SocketQuery,
};
use crate::platform::Platform;

/// The System Idle Process: not a process, no image, no token.
const IDLE_PID: u32 = 0;
/// The System process: the kernel, which has no image file.
const SYSTEM_PID: u32 = 4;

/// The Windows [`Platform`].
#[derive(Debug, Default)]
pub struct WindowsPlatform;

/// The reason for a Win32 error from a query of process `pid`.
/// `protected` is whether the OS reported the process as protected, when it
/// could be asked; `elevated` whether Navaja runs elevated.
fn classify(code: u32, protected: Option<bool>, elevated: bool) -> Reason {
    match code {
        ERROR_ACCESS_DENIED if protected == Some(true) || elevated => Reason::Protected,
        ERROR_ACCESS_DENIED => Reason::NeedsElevation,
        ERROR_INVALID_PARAMETER => Reason::Exited,
        _ => Reason::QueryFailed,
    }
}

/// 100 ns intervals since 1601-01-01 between 1601 and the Unix epoch.
const FILETIME_UNIX_EPOCH: i64 = 116_444_736_000_000_000;

/// A FILETIME (100 ns since 1601-01-01) in milliseconds since the Unix
/// epoch. A zero FILETIME means the OS didn't record the time.
fn filetime_ms(ft: i64) -> Option<i64> {
    (ft > 0).then(|| (ft - FILETIME_UNIX_EPOCH).div_euclid(10_000))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn table_error(code: u32) -> PortsError {
    PortsError {
        reason: Reason::QueryFailed,
        os_error: i32::try_from(code).ok(),
    }
}

impl Platform for WindowsPlatform {
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        let rows = sockets::read(q)?;
        Ok(sockets::verify(&rows, process::started_ms))
    }

    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        let entries = ffi::snapshot().map_err(table_error)?;
        let mut rows: Vec<_> = entries.iter().map(process::row).collect();
        rows.sort_by_key(|r| r.pid);
        Ok(ProcessTable {
            taken_ms: now_ms(),
            rows,
        })
    }

    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo {
        process::info(pid, detail)
    }

    /// The Windows service and PID 4 findings come in M5.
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
