//! Spike S4.1's throwaway probe (docs/spikes.md, S4.1): for each listener it
//! is given, it asks every field the `Platform` trait returns (socket owner,
//! image path, parent, start time, command line, working directory, user)
//! with the OS calls the platform modules plan to use (docs/architecture.md
//! §7), and records a value or one classified [`Reason`].
//!
//! Only `spikes.yml`'s `s4-1` job and a person's Windows 11 run use it
//! (`scripts/spikes/s4-1.sh`, `s4-1.ps1` and `s4-1-person.ps1`). It is
//! `#[ignore]`d, so `cargo nextest run` never starts it, and it is deleted
//! with the job (its `Lifetime:` line).
//!
//! Input, from the environment:
//! - `S4_1_TARGETS`: a tab-separated file, one listener per line: label,
//!   class, port, PID, working directory, a marker its command line holds, a
//!   substring of its image path, and its user. `-` means unknown. The PID is
//!   what the job saw with a privileged tool; when the probe can't attribute
//!   the socket, it still asks the other fields of that PID, and says so.
//! - `S4_1_OUT`: the JSON file to write; a Markdown table goes beside it
//!   (`.md`).
//! - `S4_1_VANTAGE`: a name for who runs the probe (`runner`, `root`, …).
#![allow(
    unsafe_code,
    reason = "spike S4.1's throwaway probe calls the OS directly; deleted with the s4-1 job"
)]

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use navaja_ports::{Field, Reason};
use serde::Serialize;

/// Why a field could not be read: the classified reason, and the raw OS
/// error behind it.
#[derive(Debug)]
struct Os {
    reason: Reason,
    raw: String,
}

impl Os {
    fn new(reason: Reason, raw: impl Into<String>) -> Self {
        Self {
            reason,
            raw: raw.into(),
        }
    }
}

type Probe<T> = Result<T, Os>;

/// What the probe knows about itself, for the matrix's heading.
#[derive(Debug, Serialize)]
struct Me {
    user: String,
    /// Windows: the token is elevated. Unix: the effective uid is 0.
    elevated: bool,
}

#[derive(Debug)]
struct Target {
    label: String,
    class: String,
    port: u16,
    pid: Option<u32>,
    cwd: Option<String>,
    marker: Option<String>,
    exe: Option<String>,
    user: Option<String>,
}

fn opt(s: &str) -> Option<String> {
    (s != "-" && !s.is_empty()).then(|| s.to_owned())
}

fn parse_targets(text: &str) -> Vec<Target> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|line| {
            let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            assert!(
                f.len() >= 8,
                "a target line needs 8 tab-separated fields: {line:?}"
            );
            Target {
                label: f[0].to_owned(),
                class: f[1].to_owned(),
                port: f[2].parse().expect("port"),
                pid: opt(f[3]).map(|p| p.parse().expect("pid")),
                cwd: opt(f[4]),
                marker: opt(f[5]),
                exe: opt(f[6]),
                user: opt(f[7]),
            }
        })
        .collect()
}

/// One field's answer: a value or a reason, the raw OS error behind a
/// reason, and whether the value matches what the job set up.
#[derive(Debug, Serialize)]
struct Cell<T> {
    result: Field<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw: Option<String>,
    /// `ok`, `wrong: …`, `reason`, `unclassified` (QueryFailed) or
    /// `fallback` (NotSupported).
    check: String,
}

impl<T> Cell<T> {
    fn new(p: Probe<T>, check: impl FnOnce(&T) -> Result<(), String>) -> Self {
        match p {
            Ok(v) => {
                let check = match check(&v) {
                    Ok(()) => "ok".to_owned(),
                    Err(why) => format!("wrong: {why}"),
                };
                Self {
                    result: Field::Value(v),
                    raw: None,
                    check,
                }
            }
            Err(e) => Self {
                check: match e.reason {
                    Reason::QueryFailed => "unclassified",
                    Reason::NotSupported => "fallback",
                    _ => "reason",
                }
                .to_owned(),
                result: Field::Unavailable(e.reason),
                raw: Some(e.raw),
            },
        }
    }

    fn short(&self) -> String {
        match (&self.result, self.check.as_str()) {
            (Field::Value(_), "ok") => "value".to_owned(),
            (Field::Value(_), why) => format!("value ({why})"),
            (Field::Unavailable(r), "unclassified") => {
                format!("{} (unclassified)", reason_name(*r))
            }
            (Field::Unavailable(r), _) => reason_name(*r),
        }
    }

    fn passes(&self) -> bool {
        matches!(self.check.as_str(), "ok" | "reason")
    }
}

fn reason_name(r: Reason) -> String {
    serde_json::to_value(r)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{r:?}"))
}

#[derive(Debug, Serialize)]
struct Row {
    label: String,
    class: String,
    port: u16,
    expected_pid: Option<u32>,
    /// The PID the other fields were asked of.
    asked_pid: Option<u32>,
    owner: Cell<u32>,
    image: Cell<String>,
    parent: Cell<u32>,
    started_ms: Cell<i64>,
    cmdline: Cell<Vec<String>>,
    cwd: Cell<String>,
    user: Cell<String>,
    /// Anything else the probe read, such as the Windows PEB offsets, the
    /// socket's uid or creation time, or a second way to read a field.
    notes: Vec<String>,
}

impl Row {
    fn cells(&self) -> [(&'static str, String, bool); 7] {
        [
            ("owner", self.owner.short(), self.owner.passes()),
            ("image", self.image.short(), self.image.passes()),
            ("parent", self.parent.short(), self.parent.passes()),
            ("start", self.started_ms.short(), self.started_ms.passes()),
            ("cmdline", self.cmdline.short(), self.cmdline.passes()),
            ("cwd", self.cwd.short(), self.cwd.passes()),
            ("user", self.user.short(), self.user.passes()),
        ]
    }
}

#[derive(Debug, Serialize)]
struct Report {
    spike: &'static str,
    os: &'static str,
    vantage: String,
    probe: Me,
    taken_ms: i64,
    rows: Vec<Row>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Paths compare without a trailing separator and, on Windows, without the
/// `\\?\` prefix and case.
fn same_path(got: &str, want: &str) -> bool {
    fn norm(p: &str) -> String {
        let p = p.strip_prefix(r"\\?\").unwrap_or(p);
        let p = p.trim_end_matches(['/', '\\']);
        if cfg!(windows) {
            p.to_lowercase()
        } else {
            p.to_owned()
        }
    }
    let want_canon = fs::canonicalize(want)
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned));
    norm(got) == norm(want) || want_canon.is_some_and(|w| norm(got) == norm(&w))
}

fn probe_target(t: &Target, notes: &mut Vec<String>) -> Row {
    let owner = sys::owner(t.port, notes);
    let asked = match (&owner, t.pid) {
        (Ok(pid), _) => Some(*pid),
        (Err(_), Some(pid)) => {
            notes.push(format!(
                "owner unavailable: the other fields were asked of PID {pid}, which the job saw with a privileged tool"
            ));
            Some(pid)
        }
        (Err(_), None) => None,
    };
    let no_pid = || Os::new(Reason::QueryFailed, "no PID to ask");

    let owner = Cell::new(owner, |&pid| match t.pid {
        Some(want) if want != pid => Err(format!("expected PID {want}")),
        _ => Ok(()),
    });

    let image: Probe<String> = asked.map_or_else(|| Err(no_pid()), sys::image);
    let image = Cell::new(image, |v| match &t.exe {
        Some(want) if !v.to_lowercase().contains(&want.to_lowercase()) => {
            Err(format!("expected it to contain {want}"))
        }
        _ => Ok(()),
    });
    let parent = Cell::new(asked.map_or_else(|| Err(no_pid()), sys::parent), |&p| {
        if p == 0 {
            Err("parent 0".to_owned())
        } else {
            Ok(())
        }
    });
    let now = now_ms();
    let started = Cell::new(asked.map_or_else(|| Err(no_pid()), sys::started_ms), |&s| {
        if s > 0 && s <= now + 60_000 {
            Ok(())
        } else {
            Err(format!("implausible start {s}"))
        }
    });
    let cmdline = Cell::new(
        asked.map_or_else(|| Err(no_pid()), |pid| sys::cmdline(pid, notes)),
        |args| match &t.marker {
            Some(m) if !args.join(" ").contains(m.as_str()) => Err(format!("no {m} in it")),
            _ => Ok(()),
        },
    );
    let cwd = Cell::new(
        asked.map_or_else(|| Err(no_pid()), |pid| sys::cwd(pid, notes)),
        |v| match &t.cwd {
            Some(want) if !same_path(v, want) => Err(format!("expected {want}")),
            _ => Ok(()),
        },
    );
    let user = Cell::new(
        asked.map_or_else(|| Err(no_pid()), sys::user),
        |v| match &t.user {
            Some(want) if !v.eq_ignore_ascii_case(want) => Err(format!("expected {want}")),
            _ => Ok(()),
        },
    );

    Row {
        label: t.label.clone(),
        class: t.class.clone(),
        port: t.port,
        expected_pid: t.pid,
        asked_pid: asked,
        owner,
        image,
        parent,
        started_ms: started,
        cmdline,
        cwd,
        user,
        notes: Vec::new(),
    }
}

fn markdown(report: &Report) -> String {
    let mut md = String::new();
    let _ = writeln!(
        md,
        "### S4.1 on {}, probe as {} ({}, elevated: {})\n",
        report.os, report.vantage, report.probe.user, report.probe.elevated
    );
    md.push_str(
        "| Target | Class | owner | image | parent | start | cmdline | cwd | user | Verdict |\n",
    );
    md.push_str("|---|---|---|---|---|---|---|---|---|---|\n");
    for row in &report.rows {
        let cells = row.cells();
        let pass = cells.iter().all(|c| c.2);
        let _ = write!(md, "| {} | {} |", row.label, row.class);
        for (_, short, _) in &cells {
            let _ = write!(md, " {short} |");
        }
        let _ = writeln!(md, " {} |", if pass { "PASS" } else { "FAIL" });
    }
    md
}

#[test]
#[ignore = "spike S4.1: only spikes.yml's s4-1 job and a person's run start it"]
fn s4_1_probe() {
    let targets = env::var("S4_1_TARGETS").expect("S4_1_TARGETS names the targets file");
    let out = env::var("S4_1_OUT").expect("S4_1_OUT names the JSON to write");
    let vantage = env::var("S4_1_VANTAGE").unwrap_or_else(|_| "unnamed".to_owned());
    let targets = parse_targets(&fs::read_to_string(&targets).expect("read the targets file"));

    let rows = targets
        .iter()
        .map(|t| {
            let mut notes = Vec::new();
            let mut row = probe_target(t, &mut notes);
            row.notes = notes;
            row
        })
        .collect();
    let report = Report {
        spike: "S4.1",
        os: env::consts::OS,
        vantage,
        probe: sys::me(),
        taken_ms: now_ms(),
        rows,
    };
    let json = serde_json::to_string_pretty(&report).expect("serialise the report");
    fs::write(&out, json + "\n").expect("write the JSON");
    let md_path = out.strip_suffix(".json").unwrap_or(&out).to_owned() + ".md";
    fs::write(md_path, markdown(&report)).expect("write the table");
}

// ---------------------------------------------------------------- Linux

#[cfg(target_os = "linux")]
mod sys {
    use std::io;
    use std::path::Path;

    use super::{Me, Os, Probe, Reason};

    fn os_err(what: &str, e: &io::Error) -> Os {
        let reason = match e.kind() {
            io::ErrorKind::PermissionDenied => Reason::NeedsRoot,
            io::ErrorKind::NotFound => Reason::Exited,
            _ => Reason::QueryFailed,
        };
        Os::new(
            reason,
            format!("{what}: {e} (errno {:?})", e.raw_os_error()),
        )
    }

    fn read(path: &str) -> Probe<String> {
        std::fs::read_to_string(path).map_err(|e| os_err(path, &e))
    }

    fn link(path: &str) -> Probe<String> {
        std::fs::read_link(path)
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| os_err(path, &e))
    }

    /// `/proc/net/tcp{,6}` for the listener's inode and uid, then every
    /// `/proc/<pid>/fd` for that inode.
    pub fn owner(port: u16, notes: &mut Vec<String>) -> Probe<u32> {
        let mut found = None;
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            // A kernel without IPv6 has no tcp6.
            let text = match read(table) {
                Ok(text) => text,
                Err(e) if e.reason == Reason::Exited && table.ends_with('6') => continue,
                Err(e) => return Err(e),
            };
            for line in text.lines().skip(1) {
                let f: Vec<&str> = line.split_whitespace().collect();
                if f.len() < 10 || f[3] != "0A" {
                    continue;
                }
                let local_port = f[1]
                    .rsplit(':')
                    .next()
                    .and_then(|p| u16::from_str_radix(p, 16).ok());
                if local_port == Some(port) {
                    notes.push(format!("{table}: uid {} inode {}", f[7], f[9]));
                    found = Some(f[9].to_owned());
                }
            }
        }
        let inode =
            found.ok_or_else(|| Os::new(Reason::QueryFailed, "no listener in /proc/net"))?;
        let want = format!("socket:[{inode}]");
        let mut denied = 0;
        for entry in std::fs::read_dir("/proc").map_err(|e| os_err("/proc", &e))? {
            let Ok(entry) = entry else { continue };
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let fd_dir = format!("/proc/{pid}/fd");
            let fds = match std::fs::read_dir(&fd_dir) {
                Ok(fds) => fds,
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    denied += 1;
                    continue;
                }
                Err(_) => continue,
            };
            for fd in fds.flatten() {
                if std::fs::read_link(fd.path()).is_ok_and(|t| t == Path::new(&want)) {
                    return Ok(pid);
                }
            }
        }
        notes.push(format!("{denied} fd directories were not readable"));
        if denied > 0 {
            Err(Os::new(
                Reason::NeedsRoot,
                format!("inode {inode} is in no readable /proc/<pid>/fd; {denied} were EACCES"),
            ))
        } else {
            Err(Os::new(
                Reason::QueryFailed,
                format!("inode {inode} not found"),
            ))
        }
    }

    pub fn image(pid: u32) -> Probe<String> {
        link(&format!("/proc/{pid}/exe"))
    }

    fn stat(pid: u32) -> Probe<Vec<String>> {
        let s = read(&format!("/proc/{pid}/stat"))?;
        let after = s
            .rsplit_once(')')
            .map(|(_, rest)| rest)
            .ok_or_else(|| Os::new(Reason::QueryFailed, "no ) in stat"))?;
        Ok(after.split_whitespace().map(str::to_owned).collect())
    }

    pub fn parent(pid: u32) -> Probe<u32> {
        stat(pid)?[1]
            .parse()
            .map_err(|_| Os::new(Reason::QueryFailed, "ppid"))
    }

    pub fn started_ms(pid: u32) -> Probe<i64> {
        let ticks: i64 = stat(pid)?[19]
            .parse()
            .map_err(|_| Os::new(Reason::QueryFailed, "starttime"))?;
        let btime: i64 = read("/proc/stat")?
            .lines()
            .find_map(|l| l.strip_prefix("btime "))
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| Os::new(Reason::QueryFailed, "btime"))?;
        // SAFETY: sysconf only reads a configuration value.
        let hz =
            i64::from(i32::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).unwrap_or(100));
        Ok(btime * 1000 + ticks * 1000 / hz.max(1))
    }

    pub fn cmdline(pid: u32, _notes: &mut Vec<String>) -> Probe<Vec<String>> {
        let path = format!("/proc/{pid}/cmdline");
        let bytes = std::fs::read(&path).map_err(|e| os_err(&path, &e))?;
        if bytes.is_empty() {
            return Err(Os::new(Reason::QueryFailed, "empty cmdline"));
        }
        Ok(bytes
            .split(|&b| b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect())
    }

    pub fn cwd(pid: u32, _notes: &mut Vec<String>) -> Probe<String> {
        link(&format!("/proc/{pid}/cwd"))
    }

    pub fn user(pid: u32) -> Probe<String> {
        let status = read(&format!("/proc/{pid}/status"))?;
        let uid: u32 = status
            .lines()
            .find_map(|l| l.strip_prefix("Uid:"))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| Os::new(Reason::QueryFailed, "Uid line"))?;
        Ok(super::unix::user_name(uid))
    }

    pub fn me() -> Me {
        super::unix::me()
    }
}

// ---------------------------------------------------------------- macOS

#[cfg(target_os = "macos")]
mod sys {
    use std::ffi::{CStr, c_int, c_void};
    use std::io;

    use super::{Me, Os, Probe, Reason};

    /// `PROC_PIDFDSOCKETINFO` from `sys/proc_info.h` (libc lacks it).
    const PROC_PIDFDSOCKETINFO: c_int = 3;
    /// `sizeof(struct socket_fdinfo)` on 64-bit macOS, and the offsets the
    /// probe reads in it (`sys/proc_info.h`; libc lacks the struct).
    const SOCKET_FDINFO_SIZE: usize = 792;
    const SOI_KIND: usize = 24 + 232;
    const SOI_PROTO: usize = 24 + 240;
    const INSI_LPORT: usize = SOI_PROTO + 4;
    const TCPSI_STATE: usize = SOI_PROTO + 80;
    const SOCKINFO_TCP: i32 = 2;
    const TSI_S_LISTEN: i32 = 1;
    /// `sizeof(struct kinfo_proc)` on 64-bit macOS, and the offsets the
    /// probe reads in it (`sys/sysctl.h`, `sys/proc.h`; libc lacks it).
    /// `p_pid` is checked against the PID asked, so a wrong layout shows.
    const KINFO_PROC_SIZE: usize = 648;
    const P_STARTTIME: usize = 0;
    const P_PID: usize = 40;
    const P_RUID: usize = 392;
    const E_PPID: usize = 560;

    fn errno() -> io::Error {
        io::Error::last_os_error()
    }

    fn classify(what: &str, e: &io::Error, pid: u32) -> Os {
        let code = e.raw_os_error().unwrap_or(0);
        let reason = match code {
            libc::EPERM | libc::EACCES => Reason::NeedsRoot,
            libc::ESRCH => Reason::Exited,
            // KERN_PROCARGS2 answers EINVAL for another user's process.
            libc::EINVAL if kinfo(pid).is_ok_and(|k| k.uid != super::unix::euid()) => {
                Reason::NeedsRoot
            }
            _ => Reason::QueryFailed,
        };
        Os::new(reason, format!("{what}: {e} (errno {code})"))
    }

    fn i32_at(buf: &[u8], at: usize) -> i32 {
        i32::from_ne_bytes(buf[at..at + 4].try_into().unwrap_or([0; 4]))
    }

    fn pids() -> Vec<i32> {
        let mut pids = vec![0i32; 8192];
        let bytes = c_int::try_from(pids.len() * 4).unwrap_or(c_int::MAX);
        // SAFETY: the buffer holds `bytes` bytes of i32s.
        let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(usize::try_from(n).unwrap_or(0));
        pids
    }

    /// libproc: every process's fds, then each socket fd's TCP state and
    /// local port.
    pub fn owner(port: u16, notes: &mut Vec<String>) -> Probe<u32> {
        let mut denied = 0;
        let mut sizes = std::collections::BTreeSet::new();
        for pid in pids() {
            if pid <= 0 {
                continue;
            }
            let mut fds = vec![
                libc::proc_fdinfo {
                    proc_fd: 0,
                    proc_fdtype: 0
                };
                4096
            ];
            let bytes = c_int::try_from(fds.len() * size_of::<libc::proc_fdinfo>()).unwrap_or(0);
            // SAFETY: the buffer holds `bytes` bytes of proc_fdinfo.
            let n = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDLISTFDS,
                    0,
                    fds.as_mut_ptr().cast(),
                    bytes,
                )
            };
            if n <= 0 {
                if matches!(errno().raw_os_error(), Some(libc::EPERM | libc::EACCES)) {
                    denied += 1;
                }
                continue;
            }
            fds.truncate(usize::try_from(n).unwrap_or(0) / size_of::<libc::proc_fdinfo>());
            for fd in fds {
                if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                    continue;
                }
                let mut info = [0u64; 128]; // 1024 bytes, 8-aligned
                // SAFETY: the buffer holds 1024 bytes.
                let got = unsafe {
                    libc::proc_pidfdinfo(
                        pid,
                        fd.proc_fd,
                        PROC_PIDFDSOCKETINFO,
                        info.as_mut_ptr().cast(),
                        1024,
                    )
                };
                let Ok(got) = usize::try_from(got) else {
                    continue;
                };
                if got == 0 {
                    continue;
                }
                sizes.insert(got);
                // SAFETY: `info` is 1024 initialised bytes.
                let b: &[u8] = unsafe { std::slice::from_raw_parts(info.as_ptr().cast(), 1024) };
                if i32_at(b, SOI_KIND) != SOCKINFO_TCP || i32_at(b, TCPSI_STATE) != TSI_S_LISTEN {
                    continue;
                }
                let lport = u16::from_be(i32_at(b, INSI_LPORT) as u16);
                if lport == port {
                    notes.push(format!(
                        "socket_fdinfo sizes seen: {sizes:?} (expected {SOCKET_FDINFO_SIZE})"
                    ));
                    return u32::try_from(pid).map_err(|_| Os::new(Reason::QueryFailed, "pid"));
                }
            }
        }
        notes.push(format!(
            "socket_fdinfo sizes seen: {sizes:?} (expected {SOCKET_FDINFO_SIZE}); {denied} processes refused PROC_PIDLISTFDS"
        ));
        if denied > 0 {
            Err(Os::new(
                Reason::NeedsRoot,
                format!(
                    "no readable process holds the listener; {denied} refused PROC_PIDLISTFDS with EPERM"
                ),
            ))
        } else {
            Err(Os::new(Reason::QueryFailed, "listener not found"))
        }
    }

    pub fn image(pid: u32) -> Probe<String> {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let p = c_int::try_from(pid).map_err(|_| Os::new(Reason::QueryFailed, "pid"))?;
        // SAFETY: the buffer holds PROC_PIDPATHINFO_MAXSIZE bytes.
        let n = unsafe { libc::proc_pidpath(p, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n <= 0 {
            return Err(classify("proc_pidpath", &errno(), pid));
        }
        buf.truncate(usize::try_from(n).unwrap_or(0));
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    struct Kinfo {
        ppid: u32,
        uid: u32,
        started_ms: i64,
    }

    fn kinfo(pid: u32) -> Probe<Kinfo> {
        let mut mib = [
            libc::CTL_KERN,
            libc::KERN_PROC,
            libc::KERN_PROC_PID,
            pid as c_int,
        ];
        let mut buf = [0u64; KINFO_PROC_SIZE / 8];
        let mut len = KINFO_PROC_SIZE;
        // SAFETY: `buf` holds `len` bytes; nothing is written to the kernel.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                4,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            let e = errno();
            return Err(Os::new(
                match e.raw_os_error() {
                    Some(libc::EPERM | libc::EACCES) => Reason::NeedsRoot,
                    _ => Reason::QueryFailed,
                },
                format!("sysctl KERN_PROC_PID: {e}"),
            ));
        }
        if len == 0 {
            return Err(Os::new(
                Reason::Exited,
                "sysctl KERN_PROC_PID returned nothing",
            ));
        }
        // SAFETY: `buf` is KINFO_PROC_SIZE initialised bytes.
        let b: &[u8] = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), KINFO_PROC_SIZE) };
        if len != KINFO_PROC_SIZE || i32_at(b, P_PID) != pid as i32 {
            return Err(Os::new(
                Reason::QueryFailed,
                format!("kinfo_proc layout: {len} bytes, p_pid {}", i32_at(b, P_PID)),
            ));
        }
        let sec = i64::from_ne_bytes(b[P_STARTTIME..P_STARTTIME + 8].try_into().unwrap_or([0; 8]));
        let usec = i64::from(i32_at(b, P_STARTTIME + 8));
        Ok(Kinfo {
            ppid: i32_at(b, E_PPID) as u32,
            uid: i32_at(b, P_RUID) as u32,
            started_ms: sec * 1000 + usec / 1000,
        })
    }

    pub fn parent(pid: u32) -> Probe<u32> {
        kinfo(pid).map(|k| k.ppid)
    }

    pub fn started_ms(pid: u32) -> Probe<i64> {
        kinfo(pid).map(|k| k.started_ms)
    }

    /// `sysctl KERN_PROCARGS2`: argc, the exec path, padding, then argv.
    pub fn cmdline(pid: u32, _notes: &mut Vec<String>) -> Probe<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as c_int];
        let mut buf = vec![0u8; 1 << 20];
        let mut len = buf.len();
        // SAFETY: `buf` holds `len` bytes; nothing is written to the kernel.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return Err(classify("sysctl KERN_PROCARGS2", &errno(), pid));
        }
        buf.truncate(len);
        if buf.len() < 4 {
            return Err(Os::new(Reason::QueryFailed, "short KERN_PROCARGS2"));
        }
        let argc = usize::try_from(i32_at(&buf, 0)).unwrap_or(0);
        let mut rest = buf[4..].split(|&b| b == 0).filter(|s| !s.is_empty());
        let _exec_path = rest.next();
        Ok(rest
            .take(argc)
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect())
    }

    pub fn cwd(pid: u32, _notes: &mut Vec<String>) -> Probe<String> {
        // SAFETY: an all-zero proc_vnodepathinfo is valid.
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = c_int::try_from(size_of::<libc::proc_vnodepathinfo>()).unwrap_or(0);
        // SAFETY: `info` is `size` bytes.
        let n = unsafe {
            libc::proc_pidinfo(
                pid as c_int,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                (&raw mut info).cast::<c_void>(),
                size,
            )
        };
        if n <= 0 {
            return Err(classify("PROC_PIDVNODEPATHINFO", &errno(), pid));
        }
        // SAFETY: vip_path is a NUL-terminated MAXPATHLEN array.
        let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
        Ok(path.to_string_lossy().into_owned())
    }

    pub fn user(pid: u32) -> Probe<String> {
        kinfo(pid).map(|k| super::unix::user_name(k.uid))
    }

    pub fn me() -> Me {
        super::unix::me()
    }
}

// ---------------------------------------------------------------- Unix

#[cfg(unix)]
mod unix {
    use std::ffi::CStr;

    use super::Me;

    pub fn euid() -> u32 {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() }
    }

    /// The user name for `uid`, or the uid itself.
    pub fn user_name(uid: u32) -> String {
        // SAFETY: an all-zero passwd is valid; getpwuid_r fills it from `buf`.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer is valid for the sizes given.
        let rc =
            unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
        if rc != 0 || result.is_null() || pwd.pw_name.is_null() {
            return uid.to_string();
        }
        // SAFETY: getpwuid_r succeeded, so pw_name is a NUL-terminated string in `buf`.
        unsafe { CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn me() -> Me {
        let uid = euid();
        Me {
            user: user_name(uid),
            elevated: uid == 0,
        }
    }
}

// ---------------------------------------------------------------- Windows

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, null_mut};

    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessBasicInformation, ProcessCommandLineInformation,
        ProcessWow64Information,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER,
        FILETIME, GetLastError, HANDLE, INVALID_HANDLE_VALUE, NO_ERROR,
    };
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_MODULE, MIB_TCPROW_OWNER_MODULE,
        TCP_TABLE_OWNER_MODULE_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows_sys::Win32::Security::{
        GetTokenInformation, LookupAccountSidW, SID_NAME_USE, TOKEN_ELEVATION, TOKEN_QUERY,
        TOKEN_USER, TokenElevation, TokenUser,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessInformation, GetProcessTimes, OpenProcess, OpenProcessToken,
        PROCESS_PROTECTION_LEVEL_INFORMATION, PROCESS_QUERY_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ, ProcessProtectionLevelInfo,
        QueryFullProcessImageNameW,
    };

    use super::{Me, Os, Probe, Reason};

    /// `PROTECTION_LEVEL_NONE`: not a protected process.
    const PROTECTION_LEVEL_NONE: u32 = 0xFFFF_FFFE;
    const ERROR_PARTIAL_COPY: u32 = 299;
    const STATUS_ACCESS_DENIED: i32 = 0xC000_0022_u32 as i32;
    /// Offsets in the PEB and `RTL_USER_PROCESS_PARAMETERS`, 64-bit and 32-bit
    /// (WOW64). The probe notes what it read at each, for #79.
    const PEB64_PARAMS: u64 = 0x20;
    const PARAMS64_CWD: u64 = 0x38;
    const PARAMS64_CMDLINE: u64 = 0x70;
    const PEB32_PARAMS: u64 = 0x10;
    const PARAMS32_CWD: u64 = 0x24;
    const PARAMS32_CMDLINE: u64 = 0x40;

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle is open and owned here.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn last_error() -> u32 {
        // SAFETY: GetLastError has no preconditions.
        unsafe { GetLastError() }
    }

    fn elevated() -> bool {
        let mut token = null_mut();
        // SAFETY: the pseudo-handle of this process; `token` receives a handle.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        let token = Handle(token);
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0;
        // SAFETY: `e` is a TOKEN_ELEVATION of the size given.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                (&raw mut e).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
        };
        ok != 0 && e.TokenIsElevated != 0
    }

    fn protected(pid: u32) -> Option<u32> {
        let h = open_raw(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
        let mut info = PROCESS_PROTECTION_LEVEL_INFORMATION { ProtectionLevel: 0 };
        // SAFETY: `info` is the size given.
        let ok = unsafe {
            GetProcessInformation(
                h.0,
                ProcessProtectionLevelInfo,
                (&raw mut info).cast(),
                size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32,
            )
        };
        (ok != 0 && info.ProtectionLevel != PROTECTION_LEVEL_NONE).then_some(info.ProtectionLevel)
    }

    /// ACCESS_DENIED is `Protected` for a protected process, or when the
    /// probe is already elevated; otherwise `NeedsElevation`.
    fn classify(what: &str, code: u32, pid: u32) -> Os {
        let reason = match code {
            ERROR_ACCESS_DENIED => {
                if protected(pid).is_some() || elevated() {
                    Reason::Protected
                } else {
                    Reason::NeedsElevation
                }
            }
            ERROR_INVALID_PARAMETER => Reason::Exited,
            _ => Reason::QueryFailed,
        };
        Os::new(reason, format!("{what}: Win32 error {code}"))
    }

    fn open_raw(pid: u32, access: u32) -> Result<Handle, u32> {
        // SAFETY: OpenProcess has no pointer arguments.
        let h = unsafe { OpenProcess(access, 0, pid) };
        if h.is_null() {
            Err(last_error())
        } else {
            Ok(Handle(h))
        }
    }

    fn open(pid: u32, access: u32, what: &str) -> Probe<Handle> {
        open_raw(pid, access).map_err(|code| classify(what, code, pid))
    }

    fn filetime_ms(ft: i64) -> i64 {
        // 100 ns intervals since 1601-01-01 to ms since 1970-01-01.
        ft / 10_000 - 11_644_473_600_000
    }

    fn port_of(dw: u32) -> u16 {
        u16::from_be((dw & 0xFFFF) as u16)
    }

    fn table(af: u16) -> Probe<Vec<u64>> {
        let mut size = 0u32;
        // SAFETY: a null buffer asks for the size.
        let rc = unsafe {
            GetExtendedTcpTable(
                null_mut(),
                &mut size,
                0,
                u32::from(af),
                TCP_TABLE_OWNER_MODULE_LISTENER,
                0,
            )
        };
        if rc != ERROR_INSUFFICIENT_BUFFER && rc != NO_ERROR {
            return Err(Os::new(
                Reason::QueryFailed,
                format!("GetExtendedTcpTable size: {rc}"),
            ));
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8) + 64];
        size = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
        // SAFETY: `buf` holds `size` bytes, 8-aligned.
        let rc = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
                u32::from(af),
                TCP_TABLE_OWNER_MODULE_LISTENER,
                0,
            )
        };
        if rc != NO_ERROR {
            return Err(Os::new(
                Reason::QueryFailed,
                format!("GetExtendedTcpTable: {rc}"),
            ));
        }
        Ok(buf)
    }

    /// `GetExtendedTcpTable(TCP_TABLE_OWNER_MODULE_LISTENER)`, IPv4 then IPv6.
    pub fn owner(port: u16, notes: &mut Vec<String>) -> Probe<u32> {
        let v4 = table(AF_INET)?;
        let n = (v4[0] & 0xFFFF_FFFF) as usize;
        // SAFETY: rows start 8 bytes in (the count, padded to the row's
        // alignment) and the table holds `n` of them.
        let rows: &[MIB_TCPROW_OWNER_MODULE] =
            unsafe { std::slice::from_raw_parts(v4.as_ptr().add(1).cast(), n) };
        for r in rows {
            if port_of(r.dwLocalPort) == port {
                notes.push(format!(
                    "IPv4 row: PID {}, liCreateTimestamp {} ms",
                    r.dwOwningPid,
                    filetime_ms(r.liCreateTimestamp)
                ));
                return Ok(r.dwOwningPid);
            }
        }
        let v6 = table(AF_INET6)?;
        let n = (v6[0] & 0xFFFF_FFFF) as usize;
        // SAFETY: as above, for the IPv6 rows.
        let rows: &[MIB_TCP6ROW_OWNER_MODULE] =
            unsafe { std::slice::from_raw_parts(v6.as_ptr().add(1).cast(), n) };
        for r in rows {
            if port_of(r.dwLocalPort) == port {
                notes.push(format!(
                    "IPv6 row: PID {}, liCreateTimestamp {} ms",
                    r.dwOwningPid,
                    filetime_ms(r.liCreateTimestamp)
                ));
                return Ok(r.dwOwningPid);
            }
        }
        Err(Os::new(
            Reason::QueryFailed,
            "no listener in the owner tables",
        ))
    }

    pub fn image(pid: u32) -> Probe<String> {
        let h = open(
            pid,
            PROCESS_QUERY_LIMITED_INFORMATION,
            "OpenProcess(QUERY_LIMITED)",
        )?;
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` UTF-16 units.
        if unsafe { QueryFullProcessImageNameW(h.0, 0, buf.as_mut_ptr(), &mut len) } == 0 {
            return Err(classify("QueryFullProcessImageNameW", last_error(), pid));
        }
        Ok(String::from_utf16_lossy(&buf[..len as usize]))
    }

    /// Toolhelp's snapshot.
    pub fn parent(pid: u32) -> Probe<u32> {
        // SAFETY: CreateToolhelp32Snapshot has no pointer arguments.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE {
            return Err(Os::new(
                Reason::QueryFailed,
                format!("Toolhelp: {}", last_error()),
            ));
        }
        let snap = Handle(snap);
        // SAFETY: an all-zero PROCESSENTRY32W is valid once dwSize is set.
        let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: `e` is a PROCESSENTRY32W with dwSize set.
        let mut ok = unsafe { Process32FirstW(snap.0, &mut e) };
        while ok != 0 {
            if e.th32ProcessID == pid {
                return Ok(e.th32ParentProcessID);
            }
            // SAFETY: as above.
            ok = unsafe { Process32NextW(snap.0, &mut e) };
        }
        Err(Os::new(Reason::Exited, "not in the Toolhelp snapshot"))
    }

    pub fn started_ms(pid: u32) -> Probe<i64> {
        let h = open(
            pid,
            PROCESS_QUERY_LIMITED_INFORMATION,
            "OpenProcess(QUERY_LIMITED)",
        )?;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: four FILETIMEs to fill.
        if unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u) } == 0 {
            return Err(classify("GetProcessTimes", last_error(), pid));
        }
        let ft = (i64::from(c.dwHighDateTime) << 32) | i64::from(c.dwLowDateTime);
        Ok(filetime_ms(ft))
    }

    fn read_mem(h: &Handle, addr: u64, len: usize, pid: u32) -> Probe<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut got = 0usize;
        // SAFETY: `buf` holds `len` bytes; the remote address is only read.
        let ok = unsafe {
            ReadProcessMemory(
                h.0,
                addr as *const c_void,
                buf.as_mut_ptr().cast(),
                len,
                &mut got,
            )
        };
        if ok == 0 || got != len {
            let code = last_error();
            return Err(if code == ERROR_PARTIAL_COPY {
                Os::new(
                    Reason::QueryFailed,
                    format!("ReadProcessMemory at {addr:#x}: partial copy"),
                )
            } else {
                classify(&format!("ReadProcessMemory at {addr:#x}"), code, pid)
            });
        }
        Ok(buf)
    }

    fn u64_at(b: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or([0; 4]))
    }

    fn u16_at(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(b[at..at + 2].try_into().unwrap_or([0; 2]))
    }

    fn utf16(bytes: &[u8]) -> String {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16_lossy(&units)
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Peb {
        Native,
        Wow64,
    }

    /// Opens the process for a PEB read: QUERY_INFORMATION | VM_READ, then
    /// QUERY_LIMITED | VM_READ.
    fn open_for_peb(pid: u32) -> Probe<Handle> {
        match open_raw(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ) {
            Ok(h) => Ok(h),
            Err(_) => open(
                pid,
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                "OpenProcess(QUERY_LIMITED | VM_READ)",
            ),
        }
    }

    fn wow64_peb(h: &Handle) -> Option<u64> {
        let mut peb32: usize = 0;
        // SAFETY: ProcessWow64Information fills one ULONG_PTR.
        let st = unsafe {
            NtQueryInformationProcess(
                h.0,
                ProcessWow64Information,
                (&raw mut peb32).cast(),
                size_of::<usize>() as u32,
                null_mut(),
            )
        };
        (st == 0 && peb32 != 0).then_some(peb32 as u64)
    }

    /// Reads one UNICODE_STRING of `RTL_USER_PROCESS_PARAMETERS` through the
    /// PEB, 64-bit or 32-bit.
    fn peb_string(
        h: &Handle,
        pid: u32,
        which: Peb,
        field64: u64,
        field32: u64,
        notes: &mut Vec<String>,
    ) -> Probe<String> {
        let (params, len, buf_addr, at) = match which {
            Peb::Native => {
                // PROCESS_BASIC_INFORMATION: 6 pointer-sized fields.
                let mut pbi = [0usize; 6];
                // SAFETY: `pbi` has the size of PROCESS_BASIC_INFORMATION.
                let st = unsafe {
                    NtQueryInformationProcess(
                        h.0,
                        ProcessBasicInformation,
                        pbi.as_mut_ptr().cast(),
                        size_of::<[usize; 6]>() as u32,
                        null_mut(),
                    )
                };
                if st != 0 {
                    return Err(nt_error("ProcessBasicInformation", st, pid));
                }
                let peb = pbi[1] as u64;
                let params = u64_at(&read_mem(h, peb + PEB64_PARAMS, 8, pid)?, 0);
                let s = read_mem(h, params + field64, 16, pid)?;
                (params, u16_at(&s, 0), u64_at(&s, 8), field64)
            }
            Peb::Wow64 => {
                let peb32 =
                    wow64_peb(h).ok_or_else(|| Os::new(Reason::QueryFailed, "no WOW64 PEB"))?;
                let params = u64::from(u32_at(&read_mem(h, peb32 + PEB32_PARAMS, 4, pid)?, 0));
                let s = read_mem(h, params + field32, 8, pid)?;
                (params, u16_at(&s, 0), u64::from(u32_at(&s, 4)), field32)
            }
        };
        let text = utf16(&read_mem(h, buf_addr, usize::from(len), pid)?);
        notes.push(format!(
            "{} PEB: RTL_USER_PROCESS_PARAMETERS at {params:#x}, field +{at:#x}: Length {len}, Buffer {buf_addr:#x}",
            if which == Peb::Native { "64-bit" } else { "WOW64 32-bit" }
        ));
        Ok(text)
    }

    fn nt_error(what: &str, st: i32, pid: u32) -> Os {
        if st == STATUS_ACCESS_DENIED {
            classify(what, ERROR_ACCESS_DENIED, pid)
        } else {
            Os::new(
                Reason::QueryFailed,
                format!("{what}: NTSTATUS {:#x}", st as u32),
            )
        }
    }

    /// The PEB's CommandLine (WOW64: the 32-bit PEB's), with
    /// `ProcessCommandLineInformation` noted as the alternative.
    pub fn cmdline(pid: u32, notes: &mut Vec<String>) -> Probe<Vec<String>> {
        match command_line_info(pid) {
            Ok(s) => notes.push(format!(
                "ProcessCommandLineInformation (QUERY_LIMITED): value, {} chars",
                s.chars().count()
            )),
            Err(e) => notes.push(format!(
                "ProcessCommandLineInformation (QUERY_LIMITED): {:?}, {}",
                e.reason, e.raw
            )),
        }
        let h = open_for_peb(pid)?;
        let which = if wow64_peb(&h).is_some() {
            Peb::Wow64
        } else {
            Peb::Native
        };
        if which == Peb::Wow64 {
            match peb_string(
                &h,
                pid,
                Peb::Native,
                PARAMS64_CMDLINE,
                PARAMS32_CMDLINE,
                notes,
            ) {
                Ok(s) => notes.push(format!("WOW64 target, 64-bit PEB's CommandLine: {s}")),
                Err(e) => notes.push(format!(
                    "WOW64 target, 64-bit PEB's CommandLine: {:?}",
                    e.reason
                )),
            }
        }
        // Not split into arguments: the probe only checks for the marker.
        peb_string(&h, pid, which, PARAMS64_CMDLINE, PARAMS32_CMDLINE, notes).map(|s| vec![s])
    }

    fn command_line_info(pid: u32) -> Probe<String> {
        let h = open(
            pid,
            PROCESS_QUERY_LIMITED_INFORMATION,
            "OpenProcess(QUERY_LIMITED)",
        )?;
        let mut buf = vec![0u64; 8192];
        let mut len = 0u32;
        // SAFETY: `buf` holds 64 KiB, 8-aligned.
        let st = unsafe {
            NtQueryInformationProcess(
                h.0,
                ProcessCommandLineInformation,
                buf.as_mut_ptr().cast(),
                65_536,
                &mut len,
            )
        };
        if st != 0 {
            return Err(nt_error("ProcessCommandLineInformation", st, pid));
        }
        // A UNICODE_STRING whose Buffer points into `buf`.
        let bytes: &[u8] =
            // SAFETY: `buf` is 65,536 initialised bytes.
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), 65_536) };
        let n = usize::from(u16_at(bytes, 0));
        let start = (u64_at(bytes, 8) as usize).wrapping_sub(buf.as_ptr() as usize);
        bytes
            .get(start..start + n)
            .map(utf16)
            .ok_or_else(|| Os::new(Reason::QueryFailed, "ProcessCommandLineInformation buffer"))
    }

    /// The PEB's CurrentDirectory (WOW64: the 32-bit PEB's, with the 64-bit
    /// one noted).
    pub fn cwd(pid: u32, notes: &mut Vec<String>) -> Probe<String> {
        let h = open_for_peb(pid)?;
        let which = if wow64_peb(&h).is_some() {
            Peb::Wow64
        } else {
            Peb::Native
        };
        if which == Peb::Wow64 {
            match peb_string(&h, pid, Peb::Native, PARAMS64_CWD, PARAMS32_CWD, notes) {
                Ok(s) => notes.push(format!("WOW64 target, 64-bit PEB's CurrentDirectory: {s}")),
                Err(e) => notes.push(format!(
                    "WOW64 target, 64-bit PEB's CurrentDirectory: {:?}",
                    e.reason
                )),
            }
        }
        if let Some(level) = protected(pid) {
            notes.push(format!("protection level {level:#x}"));
        }
        peb_string(&h, pid, which, PARAMS64_CWD, PARAMS32_CWD, notes)
    }

    fn token_user(token: &Handle) -> Result<String, u32> {
        let mut buf = vec![0u64; 128];
        let mut len = 0;
        // SAFETY: `buf` holds 1 KiB, 8-aligned.
        if unsafe {
            GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), 1024, &mut len)
        } == 0
        {
            return Err(last_error());
        }
        // SAFETY: GetTokenInformation wrote a TOKEN_USER at the start of `buf`.
        let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let (mut name, mut domain) = (vec![0u16; 256], vec![0u16; 256]);
        let (mut nl, mut dl) = (256u32, 256u32);
        let mut kind: SID_NAME_USE = 0;
        // SAFETY: both buffers hold the sizes given.
        let ok = unsafe {
            LookupAccountSidW(
                null(),
                sid,
                name.as_mut_ptr(),
                &mut nl,
                domain.as_mut_ptr(),
                &mut dl,
                &mut kind,
            )
        };
        if ok == 0 {
            return Err(last_error());
        }
        Ok(format!(
            "{}\\{}",
            String::from_utf16_lossy(&domain[..dl as usize]),
            String::from_utf16_lossy(&name[..nl as usize])
        ))
    }

    pub fn user(pid: u32) -> Probe<String> {
        let h = open(
            pid,
            PROCESS_QUERY_LIMITED_INFORMATION,
            "OpenProcess(QUERY_LIMITED)",
        )?;
        let mut token = null_mut();
        // SAFETY: `token` receives a handle.
        if unsafe { OpenProcessToken(h.0, TOKEN_QUERY, &mut token) } == 0 {
            return Err(classify("OpenProcessToken(TOKEN_QUERY)", last_error(), pid));
        }
        let token = Handle(token);
        token_user(&token).map_err(|code| classify("TokenUser", code, pid))
    }

    pub fn me() -> Me {
        let mut token = null_mut();
        // SAFETY: the pseudo-handle of this process.
        let user = if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } != 0
        {
            token_user(&Handle(token)).unwrap_or_else(|code| format!("error {code}"))
        } else {
            "unknown".to_owned()
        };
        Me {
            user,
            elevated: elevated(),
        }
    }
}
