//! OS-specific shell behaviour behind [`ShellPlatform`], one implementation
//! per OS, sharing code within the Unix family (docs/architecture.md §1).
//! The rest of the app reaches OS behaviour only through [`shell`].

use tauri::webview::PlatformWebview;
use tauri::{Runtime, WebviewWindow};

use crate::args::ActivationToken;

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

    /// Focuses `window`, which the caller has just shown, for a request that
    /// may carry the launcher's activation token. Only Linux uses the token,
    /// and only on a Wayland display (see [`focus_by`]); elsewhere this is
    /// `set_focus`.
    fn focus_window<R: Runtime>(
        &self,
        window: &WebviewWindow<R>,
        _token: Option<&ActivationToken>,
    ) -> tauri::Result<()> {
        window.set_focus()
    }

    /// Sets the webview engine's own preferences. Called once, on the main
    /// thread, for the main window's webview. Only macOS sets any.
    fn set_webview_preferences(&self, _webview: &PlatformWebview) {}
}

/// How a window that was just shown takes focus (roadmap M2b, item 8).
/// Only Linux can be on Wayland, so only it asks.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusBy<'a> {
    /// The window asks for focus itself (`set_focus`). On Wayland that makes
    /// GTK request a new activation token for the app's own surface, which
    /// GNOME and KDE refuse to a window the user has not just clicked.
    Request,
    /// The window hands the launcher's token to the compositor through GTK
    /// (`set_startup_id`), which sends xdg-activation's `activate` with it.
    Token(&'a ActivationToken),
}

/// How a window takes focus: with the launcher's token only when there is
/// one and the window is on a Wayland display. X11, and Windows and macOS,
/// which are never Wayland, keep `set_focus`, as does a request without a
/// token, such as the tray's.
#[cfg(any(target_os = "linux", test))]
pub fn focus_by(token: Option<&ActivationToken>, wayland: bool) -> FocusBy<'_> {
    match token {
        Some(token) if wayland => FocusBy::Token(token),
        _ => FocusBy::Request,
    }
}

static SHELL: Current = Current::new();

/// The shell platform of the OS Navaja runs on.
pub fn shell() -> &'static impl ShellPlatform {
    &SHELL
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> ActivationToken {
        ActivationToken::new("gnome-shell/navaja/1-2-host_TIME3").expect("a valid token")
    }

    #[test]
    fn a_token_on_wayland_focuses_through_the_compositor() {
        let token = token();
        assert_eq!(focus_by(Some(&token), true), FocusBy::Token(&token));
    }

    #[test]
    fn everything_else_asks_for_focus() {
        let token = token();
        // A second launch without a token, or the tray, on Wayland.
        assert_eq!(focus_by(None, true), FocusBy::Request);
        // X11, and Windows and macOS, which are never Wayland: the token is
        // not used even when one came.
        assert_eq!(focus_by(Some(&token), false), FocusBy::Request);
        assert_eq!(focus_by(None, false), FocusBy::Request);
    }
}
