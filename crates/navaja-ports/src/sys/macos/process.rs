//! Process details: `sysctl KERN_PROC_PID` for the parent, start time and
//! user, libproc for the image path, `KERN_PROCARGS2` for the command line
//! and `PROC_PIDVNODEPATHINFO` for the working directory.
//!
//! `KERN_PROC_PID` and the image path are readable for every process; the
//! command line and working directory only for one's own processes (or as
//! root), which spike S4.1 records as `needs_root`. The kernel (PID 0) has no
//! image, command line or working directory and is `Protected`; a zombie's
//! are gone, `Exited`.

use std::path::Path;

use super::ffi::{self, Errno, Kinfo};
use super::reason_of;
use crate::model::{Detail, Field, ProcessInfo, ProcessRow, Reason};

/// The start time in milliseconds since the Unix epoch.
pub(super) fn started_ms(k: &Kinfo) -> Option<i64> {
    k.start_sec
        .checked_mul(1000)?
        .checked_add(k.start_usec / 1000)
}

fn start_field(k: &Kinfo) -> Field<i64> {
    started_ms(k).map_or(Field::Unavailable(Reason::QueryFailed), Field::Value)
}

/// The kernel itself, `kernel_task`.
fn is_kernel(pid: u32) -> bool {
    pid == 0
}

/// A field read from the process's own memory or files: `Protected` for
/// the kernel, `Exited` for a zombie, else what `read` gives.
fn guarded<T>(pid: u32, k: &Kinfo, read: impl FnOnce() -> Result<T, Errno>) -> Field<T> {
    if is_kernel(pid) {
        return Field::Unavailable(Reason::Protected);
    }
    match read() {
        Ok(v) => Field::Value(v),
        Err(_) if k.zombie => Field::Unavailable(Reason::Exited),
        Err(e) => Field::Unavailable(reason_of(e)),
    }
}

fn image(pid: u32, k: &Kinfo) -> Field<String> {
    match guarded(pid, k, || ffi::image(pid)) {
        Field::Value(path) if path.is_empty() => Field::Unavailable(Reason::QueryFailed),
        field => field,
    }
}

/// One row of the process table; `None` for a PID that's gone.
pub(super) fn row(pid: u32) -> Option<ProcessRow> {
    let k = ffi::kinfo(pid).ok()?;
    Some(ProcessRow {
        pid,
        ppid: Some(k.ppid).filter(|&p| p != 0 && p != pid),
        started_ms: start_field(&k),
        image: image(pid, &k),
    })
}

/// The arguments in a `KERN_PROCARGS2` buffer: a native-endian `argc`, the
/// exec path, NUL padding, then `argc` NUL-terminated arguments (the
/// environment follows and is not read). Empty arguments between others
/// are kept, trailing ones dropped, as on Linux: Node's `process.title`,
/// which pm2 sets, writes its title over the arguments and leaves the rest
/// as NULs (spike S4.3a). Bytes that aren't UTF-8 are replaced. `None` when
/// the buffer is too short to hold `argc`.
pub(super) fn split_procargs(raw: &[u8]) -> Option<Vec<String>> {
    let argc = usize::try_from(i32::from_ne_bytes(raw.get(..4)?.try_into().ok()?)).ok()?;
    let rest = &raw[4..];
    // Skip the exec path and the padding after it.
    let mut at = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    while rest.get(at) == Some(&0) {
        at += 1;
    }
    let mut args = Vec::with_capacity(argc.min(4096));
    while args.len() < argc && at < rest.len() {
        let end = rest[at..]
            .iter()
            .position(|&b| b == 0)
            .map_or(rest.len(), |n| at + n);
        args.push(String::from_utf8_lossy(&rest[at..end]).into_owned());
        at = end + 1;
    }
    while args.last().is_some_and(String::is_empty) {
        args.pop();
    }
    Some(args)
}

/// The reason for a refused `KERN_PROCARGS2`. It answers `EINVAL`, not
/// `EPERM`, for another user's process (spike S4.1), which needs root.
pub(super) fn procargs_reason(e: Errno, target_euid: u32, own_euid: u32) -> Reason {
    if e.0 == libc::EINVAL && own_euid != 0 && target_euid != own_euid {
        Reason::NeedsRoot
    } else {
        reason_of(e)
    }
}

fn cmdline(pid: u32, k: &Kinfo) -> Field<Vec<String>> {
    if is_kernel(pid) {
        return Field::Unavailable(Reason::Protected);
    }
    match ffi::procargs(pid) {
        Ok(raw) => match split_procargs(&raw) {
            Some(args) if !args.is_empty() => Field::Value(args),
            _ if k.zombie => Field::Unavailable(Reason::Exited),
            _ => Field::Unavailable(Reason::QueryFailed),
        },
        Err(_) if k.zombie => Field::Unavailable(Reason::Exited),
        Err(e) => Field::Unavailable(procargs_reason(e, k.euid, ffi::euid())),
    }
}

fn cwd(pid: u32, k: &Kinfo) -> Field<String> {
    match guarded(pid, k, || ffi::cwd(pid)) {
        Field::Value(path) if path.is_empty() => Field::Unavailable(Reason::QueryFailed),
        field => field,
    }
}

/// Details of one process; every field is a value or its reason.
pub(super) fn info(pid: u32, detail: Detail) -> ProcessInfo {
    let k = match ffi::kinfo(pid) {
        Ok(k) => k,
        Err(e) => return ProcessInfo::unavailable(pid, detail, reason_of(e)),
    };
    let exe = image(pid, &k);
    // The image's file name, as on the other OSes; libproc's short name
    // (`p_comm`, at most 16 bytes) only when the image can't be read.
    let name = exe
        .value()
        .and_then(|path| Path::new(path).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .or_else(|| ffi::short_name(pid))
        .map_or(Field::Unavailable(Reason::QueryFailed), Field::Value);
    ProcessInfo {
        pid,
        started_ms: start_field(&k),
        name,
        exe,
        cmdline: cmdline(pid, &k),
        user: Field::Value(ffi::user_name(k.euid).unwrap_or_else(|| k.euid.to_string())),
        cwd: (detail == Detail::Why).then(|| cwd(pid, &k)),
    }
}
