//! Ending a process (#88): `OpenProcess` with `PROCESS_TERMINATE`, the
//! start time from `GetProcessTimes` on that handle, then `TerminateProcess`
//! on it. Windows has no SIGTERM, so both signals end the process.

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER};

use super::ffi::{self, Process};
use super::{IDLE_PID, SYSTEM_PID, classify, filetime_ms};
use crate::model::{KillError, ProcId, Reason, Signal, Signalled};

/// The exit code a terminated process gets, as `taskkill /F` gives.
const EXIT_CODE: u32 = 1;

/// Whether the process behind `p` started at `target.started_ms` and
/// hasn't exited.
fn same(target: ProcId, p: &Process) -> Result<bool, KillError> {
    let created = p.created().map_err(|code| KillError::Unavailable {
        reason: classify(code, p.protected(), ffi::elevated()),
    })?;
    Ok(filetime_ms(created) == Some(target.started_ms) && !p.exited())
}

/// [`Platform::signal`](crate::Platform::signal) on Windows.
pub(super) fn send(target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
    if target.pid == IDLE_PID || target.pid == SYSTEM_PID {
        return Err(KillError::Unavailable {
            reason: Reason::Protected,
        });
    }
    let p = Process::open_to_terminate(target.pid).map_err(|code| match code {
        ERROR_INVALID_PARAMETER => KillError::Gone,
        code => KillError::Unavailable {
            reason: classify(code, None, ffi::elevated()),
        },
    })?;
    if !same(target, &p)? {
        return Err(KillError::Gone);
    }
    p.terminate(EXIT_CODE).map_err(|code| {
        if p.exited() {
            // It was already exiting: TerminateProcess refuses with
            // ERROR_ACCESS_DENIED then.
            KillError::Gone
        } else if code == ERROR_ACCESS_DENIED {
            KillError::Unavailable {
                reason: classify(code, p.protected(), ffi::elevated()),
            }
        } else {
            KillError::Failed {
                os_error: i32::try_from(code).ok(),
            }
        }
    })?;
    Ok(Signalled {
        target,
        signal: sig,
    })
}

/// [`Platform::running`](crate::Platform::running) on Windows: `true` when
/// the process can't be opened for another reason than being gone.
pub(super) fn running(target: ProcId) -> bool {
    match Process::open(target.pid) {
        Ok(p) => same(target, &p).unwrap_or(true),
        Err(ERROR_INVALID_PARAMETER) => false,
        Err(_) => true,
    }
}
