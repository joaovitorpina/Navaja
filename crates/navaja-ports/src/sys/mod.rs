//! One [`Platform`](crate::Platform) per OS, chosen by `cfg(target_os)`.
//!
//! Each module starts as a stub that answers `NotSupported` or an empty list;
//! #77 to #82 fill them in. `unsafe` is allowed only in an OS's `ffi` module
//! (docs/architecture.md §2).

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
