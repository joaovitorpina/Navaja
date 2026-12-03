//! Raw OS calls for this platform. The workspace denies `unsafe_code`; this
//! module is the one place in the OS module that may use it
//! (docs/architecture.md §2). Keep each `unsafe` block small, with a
//! `// SAFETY:` comment, and expose only safe functions.
//!
//! Every function here returns the raw Win32 error code on failure;
//! `super::classify` turns it into a [`Reason`](crate::Reason), so the
//! mapping lives in safe code and is tested there.
#![allow(
    unsafe_code,
    reason = "FFI module: the only place this OS module may call the OS unsafely"
)]

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, FILETIME, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    NO_ERROR,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_MODULE, MIB_TCP6TABLE_OWNER_MODULE,
    MIB_TCPROW_OWNER_MODULE, MIB_TCPTABLE_OWNER_MODULE, MIB_UDP6ROW_OWNER_MODULE,
    MIB_UDP6TABLE_OWNER_MODULE, MIB_UDPROW_OWNER_MODULE, MIB_UDPTABLE_OWNER_MODULE,
    TCP_TABLE_OWNER_MODULE_LISTENER, UDP_TABLE_OWNER_MODULE,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, SID_NAME_USE, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
    TokenElevation, TokenUser,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessInformation, GetProcessTimes, OpenProcess, OpenProcessToken,
    PROCESS_PROTECTION_LEVEL_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    ProcessProtectionLevelInfo, QueryFullProcessImageNameW,
};

/// `PROTECTION_LEVEL_NONE`: not a protected process.
const PROTECTION_LEVEL_NONE: u32 = 0xFFFF_FFFE;

/// How often a table read is retried when the table grew between asking for
/// its size and reading it.
const TABLE_TRIES: usize = 4;

/// One row of an owner-module table, before it becomes a
/// [`Socket`](crate::Socket).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RawSocket {
    pub addr: IpAddr,
    /// Host byte order.
    pub port: u16,
    pub pid: u32,
    /// `liCreateTimestamp`, a FILETIME (100 ns since 1601), 0 when unset.
    pub created: i64,
}

/// One process in a Toolhelp snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub pid: u32,
    pub ppid: u32,
    /// `szExeFile`: the image's file name, such as `wininit.exe`.
    pub exe_name: String,
}

/// A handle this module owns and closes.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open and owned here, and closed only once.
        unsafe { CloseHandle(self.0) };
    }
}

fn last_error() -> u32 {
    // SAFETY: GetLastError has no preconditions.
    unsafe { GetLastError() }
}

/// The port in an owner table's `dwLocalPort`: network byte order in the low
/// 16 bits.
pub(super) fn port_of(dw: u32) -> u16 {
    u16::from_be((dw & 0xFFFF) as u16)
}

/// The address in an IPv4 row's `dwLocalAddr`, stored in network byte order.
pub(super) fn ipv4_of(dw: u32) -> Ipv4Addr {
    Ipv4Addr::from(dw.to_ne_bytes())
}

/// Reads one owner table: `call` is `GetExtended{Tcp,Udp}Table` for one
/// family and class, `rows_at` the offset of the rows after the count.
fn read_table<R: Copy>(
    rows_at: usize,
    call: impl Fn(*mut c_void, &mut u32) -> u32,
) -> Result<Vec<R>, u32> {
    let mut size = 0u32;
    for _ in 0..TABLE_TRIES {
        // An 8-aligned buffer: the rows hold an i64.
        let mut buf = vec![0u64; (size as usize).div_ceil(8).max(1)];
        let mut len = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
        let rc = call(buf.as_mut_ptr().cast(), &mut len);
        match rc {
            NO_ERROR => {
                // The count is the table's first field.
                let n = (buf[0] & 0xFFFF_FFFF) as usize;
                let bytes = buf.len() * 8;
                if rows_at + n.saturating_mul(size_of::<R>()) > bytes {
                    return Err(ERROR_INSUFFICIENT_BUFFER);
                }
                // SAFETY: the OS wrote `n` rows of `R` starting `rows_at`
                // bytes into `buf`, which is 8-aligned like `R`, and the
                // check above keeps them inside the buffer.
                let rows = unsafe {
                    std::slice::from_raw_parts(
                        buf.as_ptr().cast::<u8>().add(rows_at).cast::<R>(),
                        n,
                    )
                };
                return Ok(rows.to_vec());
            }
            ERROR_INSUFFICIENT_BUFFER => size = len.saturating_add(4096),
            other => return Err(other),
        }
    }
    Err(ERROR_INSUFFICIENT_BUFFER)
}

fn tcp_call(af: u16) -> impl Fn(*mut c_void, &mut u32) -> u32 {
    move |buf, len| {
        // SAFETY: `buf` holds `*len` bytes, as GetExtendedTcpTable requires.
        unsafe {
            GetExtendedTcpTable(
                buf,
                len,
                0,
                u32::from(af),
                TCP_TABLE_OWNER_MODULE_LISTENER,
                0,
            )
        }
    }
}

fn udp_call(af: u16) -> impl Fn(*mut c_void, &mut u32) -> u32 {
    move |buf, len| {
        // SAFETY: `buf` holds `*len` bytes, as GetExtendedUdpTable requires.
        unsafe { GetExtendedUdpTable(buf, len, 0, u32::from(af), UDP_TABLE_OWNER_MODULE, 0) }
    }
}

/// TCP listeners, `GetExtendedTcpTable(TCP_TABLE_OWNER_MODULE_LISTENER)`.
pub(super) fn tcp_listeners(v6: bool) -> Result<Vec<RawSocket>, u32> {
    if v6 {
        let rows: Vec<MIB_TCP6ROW_OWNER_MODULE> = read_table(
            offset_of!(MIB_TCP6TABLE_OWNER_MODULE, table),
            tcp_call(AF_INET6),
        )?;
        Ok(rows
            .iter()
            .map(|r| RawSocket {
                addr: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
                port: port_of(r.dwLocalPort),
                pid: r.dwOwningPid,
                created: r.liCreateTimestamp,
            })
            .collect())
    } else {
        let rows: Vec<MIB_TCPROW_OWNER_MODULE> = read_table(
            offset_of!(MIB_TCPTABLE_OWNER_MODULE, table),
            tcp_call(AF_INET),
        )?;
        Ok(rows
            .iter()
            .map(|r| RawSocket {
                addr: IpAddr::V4(ipv4_of(r.dwLocalAddr)),
                port: port_of(r.dwLocalPort),
                pid: r.dwOwningPid,
                created: r.liCreateTimestamp,
            })
            .collect())
    }
}

/// Bound UDP sockets, `GetExtendedUdpTable(UDP_TABLE_OWNER_MODULE)`.
pub(super) fn udp_bound(v6: bool) -> Result<Vec<RawSocket>, u32> {
    if v6 {
        let rows: Vec<MIB_UDP6ROW_OWNER_MODULE> = read_table(
            offset_of!(MIB_UDP6TABLE_OWNER_MODULE, table),
            udp_call(AF_INET6),
        )?;
        Ok(rows
            .iter()
            .map(|r| RawSocket {
                addr: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
                port: port_of(r.dwLocalPort),
                pid: r.dwOwningPid,
                created: r.liCreateTimestamp,
            })
            .collect())
    } else {
        let rows: Vec<MIB_UDPROW_OWNER_MODULE> = read_table(
            offset_of!(MIB_UDPTABLE_OWNER_MODULE, table),
            udp_call(AF_INET),
        )?;
        Ok(rows
            .iter()
            .map(|r| RawSocket {
                addr: IpAddr::V4(ipv4_of(r.dwLocalAddr)),
                port: port_of(r.dwLocalPort),
                pid: r.dwOwningPid,
                created: r.liCreateTimestamp,
            })
            .collect())
    }
}

/// Every process in a Toolhelp snapshot.
pub(super) fn snapshot() -> Result<Vec<Entry>, u32> {
    // SAFETY: CreateToolhelp32Snapshot has no pointer arguments.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(last_error());
    }
    let snap = Handle(snap);
    // SAFETY: an all-zero PROCESSENTRY32W is valid once dwSize is set.
    let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut out = Vec::new();
    // SAFETY: `e` is a PROCESSENTRY32W with dwSize set.
    let mut ok = unsafe { Process32FirstW(snap.0, &mut e) };
    while ok != 0 {
        let len = e
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(e.szExeFile.len());
        out.push(Entry {
            pid: e.th32ProcessID,
            ppid: e.th32ParentProcessID,
            exe_name: String::from_utf16_lossy(&e.szExeFile[..len]),
        });
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap.0, &mut e) };
    }
    Ok(out)
}

/// A process opened with `PROCESS_QUERY_LIMITED_INFORMATION`, the least
/// access each query here needs (spike S4.1).
pub(super) struct Process(Handle);

impl Process {
    pub(super) fn open(pid: u32) -> Result<Self, u32> {
        // SAFETY: OpenProcess has no pointer arguments.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            Err(last_error())
        } else {
            Ok(Self(Handle(h)))
        }
    }

    /// The creation time from `GetProcessTimes`, as a FILETIME.
    pub(super) fn created(&self) -> Result<i64, u32> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: four FILETIMEs for the call to fill.
        if unsafe { GetProcessTimes(self.0.0, &mut c, &mut e, &mut k, &mut u) } == 0 {
            return Err(last_error());
        }
        Ok((i64::from(c.dwHighDateTime) << 32) | i64::from(c.dwLowDateTime))
    }

    /// The full path of the image, `QueryFullProcessImageNameW` (Win32 form).
    pub(super) fn image(&self) -> Result<String, u32> {
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` UTF-16 units.
        if unsafe { QueryFullProcessImageNameW(self.0.0, 0, buf.as_mut_ptr(), &mut len) } == 0 {
            return Err(last_error());
        }
        Ok(String::from_utf16_lossy(&buf[..len as usize]))
    }

    /// The token's user as `DOMAIN\name`.
    pub(super) fn user(&self) -> Result<String, u32> {
        let mut token = null_mut();
        // SAFETY: `token` receives a handle this module then owns.
        if unsafe { OpenProcessToken(self.0.0, TOKEN_QUERY, &mut token) } == 0 {
            return Err(last_error());
        }
        token_user(&Handle(token))
    }

    /// Whether the process is a protected process (PPL), when the OS says.
    pub(super) fn protected(&self) -> Option<bool> {
        let mut info = PROCESS_PROTECTION_LEVEL_INFORMATION { ProtectionLevel: 0 };
        // SAFETY: `info` is the size given.
        let ok = unsafe {
            GetProcessInformation(
                self.0.0,
                ProcessProtectionLevelInfo,
                (&raw mut info).cast(),
                size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32,
            )
        };
        (ok != 0).then_some(info.ProtectionLevel != PROTECTION_LEVEL_NONE)
    }
}

fn token_user(token: &Handle) -> Result<String, u32> {
    // TOKEN_USER plus its SID; 1 KiB is far more than a SID needs.
    let mut buf = vec![0u64; 128];
    let mut len = 0;
    // SAFETY: `buf` holds 1 KiB, 8-aligned.
    if unsafe { GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), 1024, &mut len) }
        == 0
    {
        return Err(last_error());
    }
    // SAFETY: GetTokenInformation wrote a TOKEN_USER at the start of `buf`,
    // whose SID points into the same buffer, alive for the lookup below.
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
    let name = String::from_utf16_lossy(&name[..nl as usize]);
    let domain = String::from_utf16_lossy(&domain[..dl as usize]);
    Ok(if domain.is_empty() {
        name
    } else {
        format!("{domain}\\{name}")
    })
}

/// Whether this process runs elevated, read once.
pub(super) fn elevated() -> bool {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    *ELEVATED.get_or_init(|| {
        let mut token = null_mut();
        // SAFETY: the pseudo-handle of this process; `token` receives a
        // handle this module then owns.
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
    })
}
