//! OS-specific shell behaviour behind [`ShellPlatform`], one implementation
//! per OS, sharing code within the Unix family (docs/architecture.md §1).
//! The rest of the app reaches OS behaviour only through [`shell`].

use tauri::webview::PlatformWebview;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::Linux as Current;
#[cfg(target_os = "macos")]
use macos::MacOs as Current;
#[cfg(windows)]
use windows::Windows as Current;

/// What the shell asks of the OS it runs on.
pub trait ShellPlatform: Sync {
    /// Running as administrator (Windows) or root (Unix), which Navaja never
    /// needs.
    fn is_elevated(&self) -> bool;

    /// Whether a tray icon can be created at all. Windows and macOS always
    /// have a tray.
    fn tray_available(&self) -> bool {
        true
    }

    /// Whether the desktop shows tray icons, so that a hidden window can be
    /// reached again from the tray. Windows and macOS always have a tray, so
    /// only Linux checks, for a registered StatusNotifier host. The answer is
    /// cached for the life of the process.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(
            dead_code,
            reason = "only Linux's check calls it until close behaviour (#31)"
        )
    )]
    fn tray_host_registered(&self) -> bool {
        true
    }

    /// Starts [`Self::tray_host_registered`] off the calling thread, so that
    /// whatever asks first finds the answer ready. Nothing to do where there
    /// is no check.
    fn start_tray_host_check(&'static self) {}

    /// A second launch: hands this launch to the Navaja already running
    /// with app identifier `identifier`, if one does, and returns whether
    /// this process should now exit. Only Linux does this itself, so that
    /// the launcher's activation token reaches the running Navaja (roadmap
    /// M2b, item 8). Elsewhere, and whenever this returns false, the
    /// single-instance plugin hands a second launch over during setup.
    fn hand_off_launch(&self, _identifier: &str) -> bool {
        false
    }

    /// Whether this session can have a global shortcut (src/hotkey.rs):
    /// Windows, macOS and X11 can, a Wayland session cannot (ADR 0001).
    fn global_shortcut_available(&self) -> bool {
        true
    }

    /// Sets the webview engine's own preferences. Called once, on the main
    /// thread, for the main window's webview. Only macOS sets any.
    fn set_webview_preferences(&self, _webview: &PlatformWebview) {}
}

static SHELL: Current = Current::new();

/// The shell platform of the OS Navaja runs on.
pub fn shell() -> &'static impl ShellPlatform {
    &SHELL
}
