//! Process details from `/proc/<pid>`: `stat` for the parent, start time and
//! name, `status` for the user, and the `exe`, `cmdline` and `cwd` links.
//!
//! `stat`, `status` and `cmdline` are readable for every process; `exe` and
//! `cwd` only for one's own processes (or as root), which spike S4.1 records
//! as `needs_root`. Kernel threads have no image, command line or working
//! directory and are `Protected`; a zombie's are gone, `Exited`.

use std::path::Path;
use std::sync::OnceLock;

use procfs::process::{Process, Stat};

use super::{ffi, io_reason, reason_of};
use crate::model::{Detail, Field, ProcessInfo, ProcessRow, Reason};

/// `PF_KTHREAD` in `stat`'s flags: a kernel thread.
const PF_KTHREAD: u32 = 0x0020_0000;

/// The boot time in milliseconds since the Unix epoch, read once.
///
/// The kernel derives `btime` from the wall clock, so it can move by a second
/// when the clock is adjusted. Reading it once keeps every start time this
/// process computes, and so every [`ProcId`](crate::ProcId), stable between
/// snapshots.
fn boot_ms() -> Result<i64, Reason> {
    static BOOT_MS: OnceLock<Result<i64, Reason>> = OnceLock::new();
    *BOOT_MS.get_or_init(|| {
        let secs = procfs::boot_time_secs().map_err(|e| reason_of(&e))?;
        i64::try_from(secs)
            .ok()
            .and_then(|s| s.checked_mul(1000))
            .ok_or(Reason::QueryFailed)
    })
}

/// The start time of a process from `stat`'s `starttime` (clock ticks after
/// boot), in milliseconds since the Unix epoch.
pub(super) fn started_ms(start_ticks: u64, ticks_per_second: u64, boot_ms: i64) -> Option<i64> {
    if ticks_per_second == 0 {
        return None;
    }
    let after_boot = u128::from(start_ticks) * 1000 / u128::from(ticks_per_second);
    boot_ms.checked_add(i64::try_from(after_boot).ok()?)
}

pub(super) fn start_field(stat: &Stat) -> Field<i64> {
    boot_ms()
        .and_then(|boot| {
            started_ms(stat.starttime, procfs::ticks_per_second(), boot).ok_or(Reason::QueryFailed)
        })
        .into()
}

fn is_kernel_thread(stat: &Stat) -> bool {
    stat.flags & PF_KTHREAD != 0
}

pub(super) fn is_zombie(stat: &Stat) -> bool {
    matches!(stat.state, 'Z' | 'X')
}

fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A link under `/proc/<pid>` (`exe` or `cwd`) as a field.
fn link(
    stat: &Stat,
    read: impl FnOnce() -> procfs::ProcResult<std::path::PathBuf>,
) -> Field<String> {
    if is_kernel_thread(stat) {
        return Field::Unavailable(Reason::Protected);
    }
    match read() {
        Ok(path) if !path.as_os_str().is_empty() => Field::Value(lossy(&path)),
        Ok(_) => Field::Unavailable(Reason::QueryFailed),
        Err(_) if is_zombie(stat) => Field::Unavailable(Reason::Exited),
        Err(e) => Field::Unavailable(reason_of(&e)),
    }
}

/// One row of the process table.
pub(super) fn row(process: &Process, stat: &Stat, pid: u32) -> ProcessRow {
    ProcessRow {
        pid,
        ppid: u32::try_from(stat.ppid).ok().filter(|&p| p != 0),
        started_ms: start_field(stat),
        image: link(stat, || process.exe()),
    }
}

/// The arguments in a `cmdline` file: NUL-separated, with a NUL after the
/// last. Empty arguments are kept, except a run of them at the end, and bytes
/// that aren't UTF-8 are replaced, so one odd argument doesn't lose the rest.
/// A process that rewrote its command line with spaces (`setproctitle`)
/// comes back as one argument. Node's `process.title` (pm2's daemon and its
/// apps) also fills the old arguments with NULs, which would read as dozens
/// of empty arguments (spike S4.3a), so trailing empty arguments are
/// dropped; a real one at the end can't be told from that padding.
pub(super) fn split_cmdline(raw: &[u8]) -> Vec<String> {
    let end = raw.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let raw = &raw[..end];
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(|&b| b == 0)
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

fn cmdline(pid: u32, stat: &Stat) -> Field<Vec<String>> {
    if is_kernel_thread(stat) {
        return Field::Unavailable(Reason::Protected);
    }
    match std::fs::read(format!("/proc/{pid}/cmdline")) {
        Ok(raw) => {
            let args = split_cmdline(&raw);
            if !args.is_empty() {
                Field::Value(args)
            } else if is_zombie(stat) {
                Field::Unavailable(Reason::Exited)
            } else {
                Field::Unavailable(Reason::QueryFailed)
            }
        }
        Err(e) => Field::Unavailable(io_reason(&e)),
    }
}

fn user(process: &Process) -> Field<String> {
    match process.status() {
        Ok(status) => {
            Field::Value(ffi::user_name(status.euid).unwrap_or_else(|| status.euid.to_string()))
        }
        Err(e) => Field::Unavailable(reason_of(&e)),
    }
}

/// Details of one process; every field is a value or its reason.
pub(super) fn info(pid: u32, detail: Detail) -> ProcessInfo {
    let Ok(raw_pid) = i32::try_from(pid) else {
        return ProcessInfo::unavailable(pid, detail, Reason::Exited);
    };
    let process = match Process::new(raw_pid) {
        Ok(p) => p,
        Err(e) => return ProcessInfo::unavailable(pid, detail, reason_of(&e)),
    };
    let stat = match process.stat() {
        Ok(stat) => stat,
        Err(e) => return ProcessInfo::unavailable(pid, detail, reason_of(&e)),
    };
    let exe = link(&stat, || process.exe());
    // The image's file name, as on the other OSes; `comm` (at most 15 bytes,
    // and settable by the process) only when the image can't be read.
    let name = exe
        .value()
        .and_then(|path| Path::new(path).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .or_else(|| Some(stat.comm.clone()).filter(|c| !c.is_empty()))
        .map_or(Field::Unavailable(Reason::QueryFailed), Field::Value);
    ProcessInfo {
        pid,
        started_ms: start_field(&stat),
        name,
        exe,
        cmdline: cmdline(pid, &stat),
        user: user(&process),
        cwd: (detail == Detail::Why).then(|| link(&stat, || process.cwd())),
    }
}
