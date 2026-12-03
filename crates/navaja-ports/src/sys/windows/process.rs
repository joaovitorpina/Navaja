//! Processes: PID, parent and image name from a Toolhelp snapshot, and from
//! a `PROCESS_QUERY_LIMITED_INFORMATION` handle the start time
//! (`GetProcessTimes`), image path (`QueryFullProcessImageNameW`), user (the
//! token's) and command line (`ProcessCommandLineInformation`). For `why`
//! only, the working directory comes from the PEB, through a handle that
//! adds `PROCESS_VM_READ` (spike S4.1).
//!
//! Unelevated, the limited handle opens the user's own processes and other
//! users' non-SYSTEM ones; SYSTEM's and PPL processes refuse it
//! (`NeedsElevation`). Elevated, only a PPL refuses what it needs
//! (`Protected`). The PEB read needs more: unelevated, another user's or an
//! elevated process refuses it (`NeedsElevation`), where the command line
//! still reads; elevated, only a PPL's does (`Protected`).

use std::path::Path;

use super::ffi::{self, CommandLineError, Entry, Process};
use super::peb::{self, Param, PebError};
use super::{IDLE_PID, SYSTEM_PID, args, classify, filetime_ms};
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

/// Whether no other process can read `p`'s parameters: the System process,
/// a minimal process with no PEB (Registry, Memory Compression, Secure
/// System), a secure (isolated user mode) process such as `LsaIso.exe`, or a
/// protected one.
fn sealed(pid: u32, p: &Process) -> bool {
    pid == SYSTEM_PID
        || p.basic()
            .is_ok_and(|b| b.peb == 0 || b.secure() || b.protected())
}

/// The reason a query of `pid` through `p` failed with `code`: `Exited` once
/// the process has exited, whatever the error said; `Protected` for a
/// process whose parameters can't be read at all.
fn failed(pid: u32, code: u32, p: &Process) -> Reason {
    if p.exited() {
        Reason::Exited
    } else if sealed(pid, p) {
        Reason::Protected
    } else {
        reason(pid, code, Some(p))
    }
}

/// The reason a process gave an empty command line or working directory,
/// so that the field is a reason, never an empty string.
fn empty(pid: u32, p: &Process) -> Reason {
    if p.exited() {
        Reason::Exited
    } else if sealed(pid, p) {
        Reason::Protected
    } else {
        Reason::QueryFailed
    }
}

/// One string of `pid`'s process parameters, read from its PEB (the 32-bit
/// one for a WOW64 process). `p` is the limited handle already open.
pub(super) fn peb_string(pid: u32, p: &Process, param: Param) -> Result<String, Reason> {
    let vm = Process::open_for_peb(pid).map_err(|code| failed(pid, code, p))?;
    let at = vm.peb().map_err(|code| failed(pid, code, p))?;
    peb::read(&vm, at, param).map_err(|e| match e {
        PebError::Os(code) => failed(pid, code, p),
        PebError::NoParameters | PebError::BadString => empty(pid, p),
    })
}

/// The command line, split into arguments: `ProcessCommandLineInformation`,
/// or the PEB where this Windows lacks that call.
fn cmdline(pid: u32, p: &Process) -> Field<Vec<String>> {
    let line = match p.command_line() {
        Ok(line) => Ok(line),
        Err(CommandLineError::Unavailable) => peb_string(pid, p, Param::CommandLine),
        Err(CommandLineError::Os(code)) => Err(failed(pid, code, p)),
    };
    match line.map(|l| args::split(&l)) {
        Ok(args) if args.iter().any(|a| !a.is_empty()) => Field::Value(args),
        Ok(_) => Field::Unavailable(empty(pid, p)),
        Err(r) => Field::Unavailable(r),
    }
}

/// A working directory as Windows keeps it, `C:\work\`, without the
/// trailing backslash Windows adds, except on a drive's root (`C:\`).
pub(super) fn trim_dir(dir: &str) -> &str {
    let root = dir.len() == 3 && dir.ends_with(":\\");
    match dir.strip_suffix('\\') {
        Some(trimmed) if !root && !trimmed.is_empty() => trimmed,
        _ => dir,
    }
}

/// The working directory, from the PEB: only for `why`.
fn cwd(pid: u32, p: &Process) -> Field<String> {
    match peb_string(pid, p, Param::CurrentDirectory) {
        Ok(dir) if !dir.is_empty() => Field::Value(trim_dir(&dir).to_owned()),
        Ok(_) => Field::Unavailable(empty(pid, p)),
        Err(r) => Field::Unavailable(r),
    }
}

/// One process's details. The working directory, the one field that reads
/// the PEB, only for [`Detail::Why`].
pub(super) fn info(pid: u32, detail: Detail) -> ProcessInfo {
    let p = match open(pid) {
        Ok(p) => p,
        Err(reason) => {
            // Every field, the command line and working directory included,
            // has the reason the open gave.
            let mut info = ProcessInfo::unavailable(pid, detail, reason);
            info.exe = Field::Unavailable(no_image(pid, reason));
            if reason != Reason::Exited
                && let Some(name) = snapshot_name(pid)
            {
                info.name = Field::Value(name);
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
        cmdline: cmdline(pid, &p),
        user: p.user().map_err(|code| reason(pid, code, Some(&p))).into(),
        cwd: (detail == Detail::Why).then(|| cwd(pid, &p)),
    }
}
