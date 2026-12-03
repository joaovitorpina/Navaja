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

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, PROCESSINFOCLASS, ProcessBasicInformation,
    ProcessCommandLineInformation, ProcessWow64Information,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_PARTIAL_COPY, FILETIME, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, NO_ERROR, NTSTATUS, RtlNtStatusToDosError, STATUS_INVALID_INFO_CLASS,
    STATUS_NOT_IMPLEMENTED, STATUS_NOT_SUPPORTED, STILL_ACTIVE,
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
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessInformation, GetProcessTimes, OpenProcess,
    OpenProcessToken, PROCESS_ACCESS_RIGHTS, PROCESS_PROTECTION_LEVEL_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ,
    ProcessProtectionLevelInfo, QueryFullProcessImageNameW, TerminateProcess,
};

use super::peb::{Memory, Peb};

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

/// Why `ProcessCommandLineInformation` gave no command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandLineError {
    /// This Windows doesn't have the information class (it came in 8.1):
    /// read the PEB instead.
    Unavailable,
    /// The Win32 error for the call's NTSTATUS.
    Os(u32),
}

/// A process's PEB address and flags, from
/// `PROCESS_EXTENDED_BASIC_INFORMATION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Basic {
    /// The native PEB; 0 for a minimal process (System, Registry, Memory
    /// Compression, Secure System), which has none.
    pub peb: u64,
    pub flags: u32,
}

impl Basic {
    /// `IsProtectedProcess`.
    pub(super) fn protected(self) -> bool {
        self.flags & 0x1 != 0
    }

    /// `IsProcessDeleting`.
    pub(super) fn deleting(self) -> bool {
        self.flags & 0x4 != 0
    }

    /// `IsSecureProcess`: an isolated user mode trustlet such as
    /// `LsaIso.exe`, whose memory nothing outside it can read.
    pub(super) fn secure(self) -> bool {
        self.flags & 0x80 != 0
    }
}

/// `ProcessCommandLineInformation`'s buffer: the header and 32,767 UTF-16
/// units, rounded up to 8.
const COMMAND_LINE_BUFFER: usize = 16 + 65_536;

/// The Win32 error for an NTSTATUS, as Win32 functions would report it.
fn dos_error(status: NTSTATUS) -> u32 {
    // SAFETY: RtlNtStatusToDosError has no pointer arguments.
    unsafe { RtlNtStatusToDosError(status) }
}

#[cfg(test)]
thread_local! {
    /// How many PEB reads this thread opened, for the test that only `why`
    /// reads the PEB.
    pub(super) static PEB_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A process opened with `PROCESS_QUERY_LIMITED_INFORMATION`, the least
/// access each query here needs (spike S4.1), or with `PROCESS_VM_READ` as
/// well to read its PEB.
pub(super) struct Process(Handle);

impl Process {
    pub(super) fn open(pid: u32) -> Result<Self, u32> {
        Self::open_with(pid, PROCESS_QUERY_LIMITED_INFORMATION)
    }

    /// Opens `pid` to read its PEB: `PROCESS_QUERY_LIMITED_INFORMATION |
    /// PROCESS_VM_READ`, the least access a PEB read needs.
    pub(super) fn open_for_peb(pid: u32) -> Result<Self, u32> {
        #[cfg(test)]
        PEB_OPENS.with(|n| n.set(n.get() + 1));
        Self::open_with(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)
    }

    /// Opens `pid` to end it: `PROCESS_QUERY_LIMITED_INFORMATION |
    /// PROCESS_TERMINATE`, so the start time is checked on the handle that
    /// [`Self::terminate`] then uses (#88).
    pub(super) fn open_to_terminate(pid: u32) -> Result<Self, u32> {
        Self::open_with(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE)
    }

    /// `TerminateProcess` with `code` as the exit code. Needs a handle from
    /// [`Self::open_to_terminate`].
    pub(super) fn terminate(&self, code: u32) -> Result<(), u32> {
        // SAFETY: TerminateProcess has no pointer arguments; the handle is
        // open.
        if unsafe { TerminateProcess(self.0.0, code) } == 0 {
            Err(last_error())
        } else {
            Ok(())
        }
    }

    fn open_with(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<Self, u32> {
        // SAFETY: OpenProcess has no pointer arguments.
        let h = unsafe { OpenProcess(access, 0, pid) };
        if h.is_null() {
            Err(last_error())
        } else {
            Ok(Self(Handle(h)))
        }
    }

    /// `NtQueryInformationProcess` for a fixed-size class, into `out`.
    fn query<T>(&self, class: PROCESSINFOCLASS, out: &mut T) -> Result<(), NTSTATUS> {
        // SAFETY: `out` is a valid, writable `T` of the size given.
        let st = unsafe {
            NtQueryInformationProcess(
                self.0.0,
                class,
                std::ptr::from_mut(out).cast(),
                size_of::<T>() as u32,
                null_mut(),
            )
        };
        if st == 0 { Ok(()) } else { Err(st) }
    }

    /// The command line, `ProcessCommandLineInformation`: needs only this
    /// limited handle, and reaches elevated processes a PEB read can't
    /// (spike S4.1).
    pub(super) fn command_line(&self) -> Result<String, CommandLineError> {
        // A UNICODE_STRING followed by its buffer: a command line is at most
        // 32,767 UTF-16 units, so 64 KiB plus the header always fits.
        // 8-aligned for the pointer.
        let mut buf = vec![0u64; COMMAND_LINE_BUFFER / 8];
        let mut got = 0u32;
        // SAFETY: `buf` holds COMMAND_LINE_BUFFER bytes, 8-aligned.
        let st = unsafe {
            NtQueryInformationProcess(
                self.0.0,
                ProcessCommandLineInformation,
                buf.as_mut_ptr().cast(),
                COMMAND_LINE_BUFFER as u32,
                &mut got,
            )
        };
        match st {
            0 => {}
            STATUS_INVALID_INFO_CLASS | STATUS_NOT_IMPLEMENTED | STATUS_NOT_SUPPORTED => {
                return Err(CommandLineError::Unavailable);
            }
            st => return Err(CommandLineError::Os(dos_error(st))),
        }
        let len = usize::from((buf[0] & 0xFFFF) as u16);
        let start = (buf[1] as usize).wrapping_sub(buf.as_ptr() as usize);
        if len == 0 {
            return Ok(String::new());
        }
        if !len.is_multiple_of(2)
            || !start.is_multiple_of(2)
            || start
                .checked_add(len)
                .is_none_or(|end| end > COMMAND_LINE_BUFFER)
        {
            return Err(CommandLineError::Os(ERROR_PARTIAL_COPY));
        }
        // SAFETY: the OS wrote a UNICODE_STRING whose buffer lies inside
        // `buf` (checked above: `len` bytes from `start`, 2-aligned).
        let units = unsafe {
            std::slice::from_raw_parts(buf.as_ptr().cast::<u8>().add(start).cast::<u16>(), len / 2)
        };
        Ok(String::from_utf16_lossy(units))
    }

    /// Where the PEB is: the 32-bit one for a WOW64 process, otherwise the
    /// native one. Each NTSTATUS comes back as its Win32 error.
    pub(super) fn peb(&self) -> Result<Peb, u32> {
        let mut peb32 = 0usize;
        self.query(ProcessWow64Information, &mut peb32)
            .map_err(dos_error)?;
        if peb32 != 0 {
            return Ok(Peb::Wow64(peb32 as u64));
        }
        Ok(Peb::Native(self.basic()?.peb))
    }

    /// `ProcessBasicInformation` in its extended form: the native PEB and
    /// the process's flags. Needs only the limited handle.
    pub(super) fn basic(&self) -> Result<Basic, u32> {
        // PROCESS_EXTENDED_BASIC_INFORMATION: Size, then
        // PROCESS_BASIC_INFORMATION (six pointer-sized fields, the PEB
        // second), then the flags.
        let mut info = [0u64; 8];
        info[0] = size_of::<[u64; 8]>() as u64;
        self.query(ProcessBasicInformation, &mut info)
            .map_err(dos_error)?;
        Ok(Basic {
            peb: info[2],
            flags: (info[7] & 0xFFFF_FFFF) as u32,
        })
    }

    /// Whether the process has exited or is exiting (its handle still
    /// opens).
    pub(super) fn exited(&self) -> bool {
        let mut code = 0u32;
        // SAFETY: `code` is a u32 for the call to fill.
        let ok = unsafe { GetExitCodeProcess(self.0.0, &mut code) };
        (ok != 0 && code != STILL_ACTIVE as u32) || self.basic().is_ok_and(Basic::deleting)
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

impl Memory for Process {
    fn read(&self, addr: u64, len: usize) -> Result<Vec<u8>, u32> {
        let mut buf = vec![0u8; len];
        let mut got = 0usize;
        // SAFETY: `buf` holds `len` bytes; the address is in the other
        // process, which ReadProcessMemory checks.
        let ok = unsafe {
            ReadProcessMemory(
                self.0.0,
                addr as usize as *const c_void,
                buf.as_mut_ptr().cast(),
                len,
                &mut got,
            )
        };
        if ok == 0 {
            Err(last_error())
        } else if got != len {
            Err(ERROR_PARTIAL_COPY)
        } else {
            Ok(buf)
        }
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
