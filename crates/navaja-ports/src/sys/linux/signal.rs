//! Signals (#88): rustix's `pidfd_open` and `pidfd_send_signal`
//! (architecture §7: signals and pidfd on Unix).
//!
//! The pidfd is opened first, then the start time is checked against
//! `/proc/<pid>/stat`. A pidfd names one process for as long as it is open,
//! even after that process exits and its PID is given to another, so a
//! check that passes holds until the signal: nothing can come between them.
//! A kernel older than 5.3 has no pidfd; there the check is followed by
//! `kill(2)`, as on macOS.

use procfs::process::Process;
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, kill_process, pidfd_open, pidfd_send_signal};

use super::process::{is_zombie, start_field};
use crate::model::{Field, KillError, ProcId, Reason, Signal, Signalled};

/// Whether `target.pid` is still the process that started at
/// `target.started_ms` and hasn't exited. A zombie has exited.
fn same(target: ProcId) -> Result<bool, KillError> {
    let Ok(pid) = i32::try_from(target.pid) else {
        return Ok(false);
    };
    let stat = match Process::new(pid).and_then(|p| p.stat()) {
        Ok(stat) => stat,
        Err(e) => {
            return match super::reason_of(&e) {
                Reason::Exited => Ok(false),
                reason => Err(KillError::Unavailable { reason }),
            };
        }
    };
    if is_zombie(&stat) {
        return Ok(false);
    }
    Ok(start_field(&stat) == Field::Value(target.started_ms))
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

fn rustix_signal(sig: Signal) -> rustix::process::Signal {
    match sig {
        Signal::Term => rustix::process::Signal::TERM,
        Signal::Kill => rustix::process::Signal::KILL,
    }
}

/// [`Platform::signal`](crate::Platform::signal) on Linux.
pub(super) fn send(target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
    let pid = i32::try_from(target.pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or(KillError::Gone)?;
    let pidfd = match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(fd) => Some(fd),
        Err(Errno::NOSYS) => None,
        Err(e) => return Err(os_error(e)),
    };
    if !same(target)? {
        return Err(KillError::Gone);
    }
    let sent = match &pidfd {
        Some(fd) => pidfd_send_signal(fd, rustix_signal(sig)),
        None => kill_process(pid, rustix_signal(sig)),
    };
    sent.map_err(os_error)?;
    Ok(Signalled {
        target,
        signal: sig,
    })
}

/// [`Platform::running`](crate::Platform::running) on Linux: `true` when
/// `/proc/<pid>/stat` can't be read for another reason than the process
/// being gone.
pub(super) fn running(target: ProcId) -> bool {
    same(target).unwrap_or(true)
}
