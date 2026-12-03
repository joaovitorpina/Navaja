//! Signals (#88): the start time from `sysctl KERN_PROC_PID`, then rustix's
//! `kill_process` (architecture §7: signals on Unix).

use rustix::io::Errno;
use rustix::process::{Pid, kill_process};

use super::ffi::{self, Errno as SysErrno};
use super::process::started_ms;
use super::reason_of;
use crate::model::{KillError, ProcId, Reason, Signal, Signalled};

/// Whether `target.pid` is still the process that started at
/// `target.started_ms` and hasn't exited. A zombie has exited.
fn same(target: ProcId) -> Result<bool, KillError> {
    match ffi::kinfo(target.pid) {
        Ok(k) => Ok(!k.zombie && started_ms(&k) == Some(target.started_ms)),
        Err(SysErrno(libc::ESRCH)) => Ok(false),
        Err(e) => Err(KillError::Unavailable {
            reason: reason_of(e),
        }),
    }
}

fn os_error(e: Errno) -> KillError {
    match e {
        Errno::SRCH => KillError::Gone,
        Errno::PERM => KillError::Unavailable {
            reason: Reason::NeedsRoot,
        },
        e => KillError::Failed {
            os_error: Some(e.raw_os_error()),
        },
    }
}

/// [`Platform::signal`](crate::Platform::signal) on macOS.
pub(super) fn send(target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
    let pid = i32::try_from(target.pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or(KillError::Gone)?;
    if !same(target)? {
        return Err(KillError::Gone);
    }
    let raw = match sig {
        Signal::Term => rustix::process::Signal::TERM,
        Signal::Kill => rustix::process::Signal::KILL,
    };
    kill_process(pid, raw).map_err(os_error)?;
    Ok(Signalled {
        target,
        signal: sig,
    })
}

/// [`Platform::running`](crate::Platform::running) on macOS: `true` when
/// the process can't be read for another reason than being gone.
pub(super) fn running(target: ProcId) -> bool {
    same(target).unwrap_or(true)
}
