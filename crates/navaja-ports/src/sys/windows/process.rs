//! Processes: PID, parent and image name from a Toolhelp snapshot, and from
//! a `PROCESS_QUERY_LIMITED_INFORMATION` handle the start time
//! (`GetProcessTimes`), image path (`QueryFullProcessImageNameW`) and user
//! (the token's).
//!
//! Unelevated, that handle opens the user's own processes and other users'
//! non-SYSTEM ones; SYSTEM's and PPL processes refuse it (`NeedsElevation`).
//! Elevated, only a PPL refuses what it needs (`Protected`) (spike S4.1).

use std::path::Path;

use super::ffi::{self, Entry, Process};
use super::{IDLE_PID, SYSTEM_PID, classify, filetime_ms};
use crate::model::{Detail, Field, ProcessInfo, ProcessRow, Reason};

/// The reason for `code` from a query of `pid`, opened as `process` when
/// the open itself succeeded.
fn reason(pid: u32, code: u32, process: Option<&Process>) -> Reason {
    if pid == IDLE_PID {
        return Reason::Protected;
    }
    classify(code, process.and_then(Process::protected), ffi::elevated())
}

fn open(pid: u32) -> Result<Process, Reason> {
    if pid == IDLE_PID {
        // OpenProcess(0) fails with ERROR_INVALID_PARAMETER, which would read
        // as `Exited`.
        return Err(Reason::Protected);
    }
    Process::open(pid).map_err(|code| reason(pid, code, None))
}

fn started(pid: u32, p: &Process) -> Field<i64> {
    p.created()
        .map_err(|code| reason(pid, code, Some(p)))
        .and_then(|ft| filetime_ms(ft).ok_or(Reason::QueryFailed))
        .into()
}

/// The reason an image path is missing: the kernel (System) has no image
/// file, whatever else stopped the read.
fn no_image(pid: u32, reason: Reason) -> Reason {
    if pid == SYSTEM_PID {
        Reason::Protected
    } else {
        reason
    }
}

fn image(pid: u32, p: &Process) -> Field<String> {
    p.image()
        .map_err(|code| no_image(pid, reason(pid, code, Some(p))))
        .into()
}

/// The start time of `pid`, for owner verification.
pub(super) fn started_ms(pid: u32) -> Field<i64> {
    match open(pid) {
        Ok(p) => started(pid, &p),
        Err(r) => Field::Unavailable(r),
    }
}

/// Toolhelp's parent: `None` for the Idle and System processes, whose parent
/// is the Idle process, which is no process.
fn ppid(e: &Entry) -> Option<u32> {
    (e.pid != IDLE_PID && e.pid != SYSTEM_PID).then_some(e.ppid)
}

/// One row of the process table.
pub(super) fn row(e: &Entry) -> ProcessRow {
    let (started_ms, image) = match open(e.pid) {
        Ok(p) => (started(e.pid, &p), image(e.pid, &p)),
        Err(r) => (
            Field::Unavailable(r),
            Field::Unavailable(no_image(e.pid, r)),
        ),
    };
    ProcessRow {
        pid: e.pid,
        ppid: ppid(e),
        started_ms,
        image,
    }
}

/// The file name of an image path, such as `dotnet.exe`.
pub(super) fn file_name(image: &str) -> Option<String> {
    Path::new(image)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// Toolhelp's image name for `pid`, for a process whose image path can't be
/// read: the name of a SYSTEM or PPL process is still known unelevated.
fn snapshot_name(pid: u32) -> Option<String> {
    ffi::snapshot()
        .ok()?
        .into_iter()
        .find(|e| e.pid == pid)
        .map(|e| e.exe_name)
}

/// One process's details. The command line and working directory are
/// `NotSupported` until #79.
pub(super) fn info(pid: u32, detail: Detail) -> ProcessInfo {
    let p = match open(pid) {
        Ok(p) => p,
        Err(reason) => {
            let mut info = ProcessInfo::unavailable(pid, detail, reason);
            info.exe = Field::Unavailable(no_image(pid, reason));
            if reason != Reason::Exited {
                info.cmdline = Field::Unavailable(Reason::NotSupported);
                info.cwd =
                    (detail == Detail::Why).then_some(Field::Unavailable(Reason::NotSupported));
                if let Some(name) = snapshot_name(pid) {
                    info.name = Field::Value(name);
                }
            }
            return info;
        }
    };
    let exe = image(pid, &p);
    let name = match exe.value().and_then(|path| file_name(path)) {
        Some(n) => Field::Value(n),
        None => snapshot_name(pid)
            .ok_or(exe.reason().unwrap_or(Reason::QueryFailed))
            .into(),
    };
    ProcessInfo {
        pid,
        started_ms: started(pid, &p),
        name,
        exe,
        cmdline: Field::Unavailable(Reason::NotSupported),
        user: p.user().map_err(|code| reason(pid, code, Some(&p))).into(),
        cwd: (detail == Detail::Why).then_some(Field::Unavailable(Reason::NotSupported)),
    }
}
