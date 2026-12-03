//! The PEB layout: where a process's `RTL_USER_PROCESS_PARAMETERS` and its
//! `CommandLine` and `CurrentDirectory` strings are, for 64-bit targets and
//! for 32-bit (WOW64) ones. The PEB is undocumented, so every offset lives
//! here and nowhere else (roadmap §3, "Undocumented OS interfaces change").
//!
//! The code only walks the layout; it reads memory through [`Memory`], so the
//! version fixtures in `tests/fixtures/windows/` replay it without a process
//! (spike S4.1 recorded the same offsets on windows-2025).

#[cfg(not(target_pointer_width = "64"))]
compile_error!("sys/windows reads 64-bit and WOW64 PEBs, so Navaja must be a 64-bit build");

/// `PEB.ProcessParameters`, 64-bit.
const PEB64_PARAMS: u64 = 0x20;
/// `PEB32.ProcessParameters`, WOW64.
const PEB32_PARAMS: u64 = 0x10;
/// `RTL_USER_PROCESS_PARAMETERS.Flags`, the same in both layouts.
const PARAMS_FLAGS: u64 = 0x08;
/// `RTL_USER_PROC_PARAMS_NORMALIZED`: string buffers hold addresses, not
/// offsets from the parameters block. Clear only while a process starts.
const PARAMS_NORMALIZED: u32 = 0x1;
/// `CurrentDirectory.DosPath` and `CommandLine`, 64-bit.
const PARAMS64_CWD: u64 = 0x38;
const PARAMS64_CMDLINE: u64 = 0x70;
/// The same, in the 32-bit layout.
const PARAMS32_CWD: u64 = 0x24;
const PARAMS32_CMDLINE: u64 = 0x40;

/// A process's memory, read at an address in its address space.
pub(super) trait Memory {
    /// Exactly `len` bytes at `addr`, or the Win32 error that stopped it.
    fn read(&self, addr: u64, len: usize) -> Result<Vec<u8>, u32>;
}

/// Where a process's PEB is, and which layout it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Peb {
    /// A 64-bit process: `ProcessBasicInformation`'s `PebBaseAddress`.
    Native(u64),
    /// A 32-bit process under WOW64: `ProcessWow64Information`'s 32-bit PEB.
    /// Its 64-bit PEB holds the command line too, but its `CurrentDirectory`
    /// reads `C:\Windows\` (spike S4.1), so only the 32-bit one is used.
    Wow64(u64),
}

/// A string in `RTL_USER_PROCESS_PARAMETERS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Param {
    CommandLine,
    /// `CurrentDirectory.DosPath`, with Windows's trailing backslash.
    CurrentDirectory,
}

/// Why a PEB read gave no string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PebError {
    /// A memory read failed with this Win32 error.
    Os(u32),
    /// The process has no PEB or no parameters block: a minimal process
    /// (System, Registry, Memory Compression, Secure System), or one that
    /// hasn't finished starting.
    NoParameters,
    /// The `UNICODE_STRING` is malformed: an odd length, a length past its
    /// maximum, or a null buffer with a length.
    BadString,
}

impl From<u32> for PebError {
    fn from(code: u32) -> Self {
        Self::Os(code)
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut x = [0u8; 8];
    x.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(x)
}

/// Reads one string of the process parameters through the PEB.
pub(super) fn read(mem: &impl Memory, peb: Peb, param: Param) -> Result<String, PebError> {
    let (params, field) = match peb {
        Peb::Native(0) | Peb::Wow64(0) => return Err(PebError::NoParameters),
        Peb::Native(at) => (
            u64_at(&mem.read(at + PEB64_PARAMS, 8)?, 0),
            match param {
                Param::CommandLine => PARAMS64_CMDLINE,
                Param::CurrentDirectory => PARAMS64_CWD,
            },
        ),
        Peb::Wow64(at) => (
            u64::from(u32_at(&mem.read(at + PEB32_PARAMS, 4)?, 0)),
            match param {
                Param::CommandLine => PARAMS32_CMDLINE,
                Param::CurrentDirectory => PARAMS32_CWD,
            },
        ),
    };
    if params == 0 {
        return Err(PebError::NoParameters);
    }
    let normalized = u32_at(&mem.read(params + PARAMS_FLAGS, 4)?, 0) & PARAMS_NORMALIZED != 0;
    // UNICODE_STRING: Length and MaximumLength (bytes), then the buffer's
    // address, pointer-aligned: at 8 in the 64-bit layout, 4 in the 32-bit.
    let (len, max, buffer) = match peb {
        Peb::Native(_) => {
            let s = mem.read(params + field, 16)?;
            (u16_at(&s, 0), u16_at(&s, 2), u64_at(&s, 8))
        }
        Peb::Wow64(_) => {
            let s = mem.read(params + field, 8)?;
            (u16_at(&s, 0), u16_at(&s, 2), u64::from(u32_at(&s, 4)))
        }
    };
    if len == 0 {
        return Ok(String::new());
    }
    if !len.is_multiple_of(2) || len > max || buffer == 0 {
        return Err(PebError::BadString);
    }
    let buffer = if normalized { buffer } else { params + buffer };
    let bytes = mem.read(buffer, usize::from(len))?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    Ok(String::from_utf16_lossy(&units))
}
