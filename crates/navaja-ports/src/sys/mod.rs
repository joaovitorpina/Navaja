//! One [`Platform`](crate::Platform) per OS, chosen by `cfg(target_os)`.
//!
//! Linux (#77), Windows (#78, #79) and macOS (#81) read the OS; each
//! signals a process after re-checking its start time (#88). `unsafe` is
//! allowed only in an OS's `ffi`
//! module (docs/architecture.md §2).

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("navaja-ports supports Windows, Linux and macOS only");

#[cfg(target_os = "linux")]
pub use linux::LinuxPlatform as NativePlatform;
#[cfg(target_os = "macos")]
pub use macos::MacosPlatform as NativePlatform;
#[cfg(target_os = "windows")]
pub use windows::WindowsPlatform as NativePlatform;

/// The platform for the OS this build targets.
pub fn native() -> NativePlatform {
    NativePlatform
}

/// This process's effective uid (Unix), which the kill plan compares with a
/// holder's; `None` on Windows, which has no uid.
#[cfg(target_os = "linux")]
pub(crate) fn euid() -> Option<u32> {
    Some(linux::euid())
}

/// This process's effective uid (Unix), which the kill plan compares with a
/// holder's; `None` on Windows, which has no uid.
#[cfg(target_os = "macos")]
pub(crate) fn euid() -> Option<u32> {
    Some(macos::euid())
}

/// This process's effective uid (Unix), which the kill plan compares with a
/// holder's; `None` on Windows, which has no uid.
#[cfg(target_os = "windows")]
pub(crate) fn euid() -> Option<u32> {
    None
}
