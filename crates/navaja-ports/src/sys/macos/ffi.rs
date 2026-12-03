//! Raw OS calls for this platform. The workspace denies `unsafe_code`; this
//! module is the one place in the OS module that may use it
//! (docs/architecture.md §2). Keep each `unsafe` block small, with a
//! `// SAFETY:` comment, and expose only safe functions.
//!
//! Every call here hands back raw values or bytes; the decoding and every
//! decision about what they mean live in the safe modules beside it.
#![allow(
    unsafe_code,
    reason = "FFI module: the only place this OS module may call the OS unsafely"
)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;

use libproc::bsd_info::BSDInfo;
use libproc::file_info::{ListFDs, ProcFDType, pidfdinfo};
use libproc::net_info::{SocketFDInfo, SocketInfoKind};
use libproc::proc_pid::{listpidinfo, name, pidinfo, pidpath};
use libproc::processes::{ProcFilter, pids_by_type};

/// An OS error number; 0 when the call failed without one (a layout the
/// module doesn't recognise, or a short answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Errno(pub i32);

/// libproc reports a failed call as text that ends in the call's `errno`
/// (`"return code = 0, errno = 1, message = 'Operation not permitted'"`,
/// its `helpers::get_errno_with_message`); this reads the number back.
pub(super) fn errno_in(message: &str) -> Errno {
    message
        .split("errno = ")
        .nth(1)
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|digits| digits.parse().ok())
        .map_or(Errno(0), Errno)
}

fn last_errno() -> Errno {
    Errno(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
}

/// A PID as the C calls take it; `None` past `i32::MAX`, which no process has.
fn c_pid(pid: u32) -> Option<c_int> {
    c_int::try_from(pid).ok()
}

/// This process's effective uid.
pub(super) fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// Every PID on the system (libproc `proc_listallpids`).
pub(super) fn all_pids() -> Result<Vec<u32>, Errno> {
    pids_by_type(ProcFilter::All).map_err(|e| Errno(e.raw_os_error().unwrap_or(0)))
}

/// The executable's full path (libproc `proc_pidpath`).
pub(super) fn image(pid: u32) -> Result<String, Errno> {
    let p = c_pid(pid).ok_or(Errno(libc::ESRCH))?;
    pidpath(p).map_err(|m| errno_in(&m))
}

/// The process's short name (libproc `proc_name`), for when its image
/// can't be read.
pub(super) fn short_name(pid: u32) -> Option<String> {
    name(c_pid(pid)?).ok().filter(|n| !n.is_empty())
}

/// The fds of `pid` that are sockets (`PROC_PIDLISTFDS`). Without root,
/// macOS refuses this for any other user's process with `EPERM` (spike S4.1).
pub(super) fn socket_fds(pid: u32) -> Result<Vec<i32>, Errno> {
    let p = c_pid(pid).ok_or(Errno(libc::ESRCH))?;
    let info = pidinfo::<BSDInfo>(p, 0).map_err(|m| errno_in(&m))?;
    if info.pbi_nfiles == 0 {
        return Ok(Vec::new());
    }
    // `pbi_nfiles` is the size of the fd table, so it bounds the open fds;
    // the slack covers fds opened between the two calls.
    let room = usize::try_from(info.pbi_nfiles).unwrap_or(usize::MAX / 2) + 16;
    let fds = listpidinfo::<ListFDs>(p, room).map_err(|m| errno_in(&m))?;
    Ok(fds
        .into_iter()
        .filter(|fd| fd.proc_fdtype == ProcFDType::Socket as u32)
        .map(|fd| fd.proc_fd)
        .collect())
}

/// What `PROC_PIDFDSOCKETINFO` says about one IPv4 or IPv6 socket, raw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RawInSocket {
    /// The kernel's handle for the socket, as `pcblist_n`'s `xso_so` gives it.
    pub so: u64,
    /// `IPPROTO_TCP` or `IPPROTO_UDP`.
    pub protocol: i32,
    /// The TCP state (`TSI_S_*`); `None` for a socket that isn't TCP.
    pub tcp_state: Option<i32>,
    /// `INI_IPV4` and `INI_IPV6` (`insi_vflag`).
    pub vflag: u8,
    /// The local address union: an `in6_addr`, or an IPv4 address in its
    /// last 4 bytes.
    pub laddr: [u8; 16],
    /// Local and foreign port, in network byte order.
    pub lport: u16,
    pub fport: u16,
}

/// The `in_port_t` that `insi_lport` and `insi_fport` hold in an `int`.
fn port_of(raw: c_int) -> u16 {
    u16::try_from(raw & 0xffff).unwrap_or(0)
}

/// One socket fd of `pid`; `None` when it isn't an IPv4 or IPv6 socket.
pub(super) fn in_socket(pid: u32, fd: i32) -> Result<Option<RawInSocket>, Errno> {
    let p = c_pid(pid).ok_or(Errno(libc::ESRCH))?;
    let info: SocketFDInfo = pidfdinfo(p, fd).map_err(|m| errno_in(&m))?;
    let si = &info.psi;
    let (ini, tcp_state) = match SocketInfoKind::from(si.soi_kind) {
        // SAFETY: the kernel fills `pri_tcp` when `soi_kind` is
        // SOCKINFO_TCP (sys/proc_info.h), and every bit pattern is a valid
        // value of its plain integer fields.
        SocketInfoKind::Tcp => unsafe {
            (
                si.soi_proto.pri_tcp.tcpsi_ini,
                Some(si.soi_proto.pri_tcp.tcpsi_state),
            )
        },
        // SAFETY: as above, `pri_in` for SOCKINFO_IN.
        SocketInfoKind::In => unsafe { (si.soi_proto.pri_in, None) },
        _ => return Ok(None),
    };
    // SAFETY: both members of the address union are 16 plain bytes; reading
    // it as an `in6_addr` sees every byte, and the IPv4 member's address is
    // its last 4.
    let laddr = unsafe { ini.insi_laddr.ina_6.s6_addr };
    Ok(Some(RawInSocket {
        so: si.soi_so,
        protocol: si.soi_protocol,
        tcp_state,
        vflag: ini.insi_vflag,
        laddr,
        lport: port_of(ini.insi_lport),
        fport: port_of(ini.insi_fport),
    }))
}

/// `sizeof(struct kinfo_proc)` on 64-bit macOS, and the offsets read in it
/// (`sys/sysctl.h`, `sys/proc.h`; libc lacks the struct). Spike S4.1's probe
/// read `p_starttime`, `p_pid`, `p_ruid` and `e_ppid` at these offsets on
/// macos-26; `p_pid` is checked against the PID asked, so a moved layout
/// shows as an error, not as wrong values.
const KINFO_PROC_SIZE: usize = 648;
const P_STARTTIME: usize = 0;
const P_STAT: usize = 36;
const P_PID: usize = 40;
const CR_UID: usize = 420;
const E_PPID: usize = 560;
/// `SZOMB` in `p_stat`.
const SZOMB: u8 = 5;

/// The fields of `kinfo_proc` this module uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Kinfo {
    pub ppid: u32,
    /// Effective uid (`e_ucred.cr_uid`), as `ps` shows the user.
    pub euid: u32,
    pub start_sec: i64,
    pub start_usec: i64,
    pub zombie: bool,
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map_or(0, i32::from_ne_bytes)
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u32::from_ne_bytes)
}

fn i64_at(b: &[u8], at: usize) -> i64 {
    b.get(at..at + 8)
        .and_then(|s| s.try_into().ok())
        .map_or(0, i64::from_ne_bytes)
}

/// `sysctl KERN_PROC_PID`: readable for every process without root.
pub(super) fn kinfo(pid: u32) -> Result<Kinfo, Errno> {
    let p = c_pid(pid).ok_or(Errno(libc::ESRCH))?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, p];
    let mut buf = [0u64; KINFO_PROC_SIZE / 8];
    let mut len = KINFO_PROC_SIZE;
    // SAFETY: `mib` holds the 4 names passed, `buf` is writable for `len`
    // bytes and `len` is a live local; nothing is written to the kernel.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            buf.as_mut_ptr().cast::<c_void>(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return Err(last_errno());
    }
    // A PID with no process answers with nothing.
    if len == 0 {
        return Err(Errno(libc::ESRCH));
    }
    let b: Vec<u8> = buf.iter().flat_map(|w| w.to_ne_bytes()).collect();
    if len != KINFO_PROC_SIZE || i32_at(&b, P_PID) != p {
        return Err(Errno(0));
    }
    Ok(Kinfo {
        ppid: u32_at(&b, E_PPID),
        euid: u32_at(&b, CR_UID),
        start_sec: i64_at(&b, P_STARTTIME),
        start_usec: i64::from(i32_at(&b, P_STARTTIME + 8)),
        zombie: b.get(P_STAT) == Some(&SZOMB),
    })
}

/// `sysctl KERN_PROCARGS2`, raw: `argc`, the exec path, padding, the
/// arguments, then the environment. Another user's process answers
/// `EINVAL` (spike S4.1).
pub(super) fn procargs(pid: u32) -> Result<Vec<u8>, Errno> {
    let p = c_pid(pid).ok_or(Errno(libc::ESRCH))?;
    let mut argmax: c_int = 0;
    let mut len = size_of::<c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: `argmax` is a live c_int and `len` its size.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&raw mut argmax).cast::<c_void>(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return Err(last_errno());
    }
    let mut buf = vec![0u8; usize::try_from(argmax).unwrap_or(0).max(4096)];
    let mut len = buf.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, p];
    // SAFETY: `mib` holds the 3 names passed, `buf` is writable for `len`
    // bytes; nothing is written to the kernel.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast::<c_void>(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return Err(last_errno());
    }
    buf.truncate(len);
    Ok(buf)
}

/// The working directory (`PROC_PIDVNODEPATHINFO`); `EPERM` for another
/// user's process (spike S4.1).
pub(super) fn cwd(pid: u32) -> Result<String, Errno> {
    let p = c_pid(pid).ok_or(Errno(libc::ESRCH))?;
    // SAFETY: proc_vnodepathinfo is plain C data, valid when all zero.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = c_int::try_from(size_of::<libc::proc_vnodepathinfo>()).unwrap_or(c_int::MAX);
    // SAFETY: `info` is writable for `size` bytes.
    let n = unsafe {
        libc::proc_pidinfo(
            p,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast::<c_void>(),
            size,
        )
    };
    if n <= 0 {
        return Err(last_errno());
    }
    // libc spells `vip_path[MAXPATHLEN]` as 32 rows of 32. The kernel
    // NUL-terminates the path; a full buffer without one is cut at its end
    // rather than read past.
    let bytes: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .iter()
        .flatten()
        .take_while(|&&c| c != 0)
        .map(|&c| c.to_ne_bytes()[0])
        .collect();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Reads a `sysctl` by name, such as `net.inet.tcp.pcblist_n`, growing the
/// buffer while the list grows between the size query and the read.
pub(super) fn sysctl_by_name(name: &CStr) -> Result<Vec<u8>, Errno> {
    for _ in 0..5 {
        let mut len: usize = 0;
        // SAFETY: a null buffer asks only for the size, written to `len`.
        let rc = unsafe {
            libc::sysctlbyname(name.as_ptr(), ptr::null_mut(), &mut len, ptr::null_mut(), 0)
        };
        if rc != 0 {
            return Err(last_errno());
        }
        let mut buf = vec![0u8; len + len / 4 + 4096];
        let mut len = buf.len();
        // SAFETY: `buf` is writable for `len` bytes; nothing is written to
        // the kernel.
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast::<c_void>(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            buf.truncate(len);
            return Ok(buf);
        }
        let e = last_errno();
        if e != Errno(libc::ENOMEM) {
            return Err(e);
        }
    }
    Err(Errno(libc::ENOMEM))
}

/// The largest buffer `user_name` grows to before giving up.
const MAX_BUF: usize = 1 << 20;

/// The user name for `uid` from the system's user database (Open Directory
/// included), or `None` when it has no entry.
pub(super) fn user_name(uid: u32) -> Option<String> {
    let mut buf: Vec<c_char> = vec![0; 1024];
    loop {
        // SAFETY: `passwd` is a plain C struct of pointers and integers, for
        // which all zero bytes is a valid value.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = ptr::null_mut();
        // SAFETY: every pointer is valid for the call: `pwd` and `result` are
        // live locals, and `buf` is writable for `buf.len()` bytes.
        let rc =
            unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
        if rc == libc::ERANGE && buf.len() < MAX_BUF {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() || pwd.pw_name.is_null() {
            return None;
        }
        // SAFETY: on success `pw_name` points to a NUL-terminated string
        // inside `buf`, which outlives this borrow.
        let name = unsafe { CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned();
        return (!name.is_empty()).then_some(name);
    }
}
