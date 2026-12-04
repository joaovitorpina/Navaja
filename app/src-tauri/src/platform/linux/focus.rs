//! Focus for a second launch on Wayland (roadmap M2b, item 8;
//! docs/architecture.md §5). GNOME and KDE give focus only to a window that
//! brings an activation token the compositor issued for a user action. The
//! launcher got one for the user's click, and the second launch forwards it
//! (`handoff.rs`). `set_focus` would instead have GTK ask for a new token
//! for Navaja's own surface, which the compositor refuses when the user has
//! not just clicked Navaja.
//!
//! GTK sends xdg-activation's `activate` with the token when it is set as
//! the window's startup id (GTK 3.24: `gtk_window_set_startup_id`, then
//! `gdk_wayland_window_set_startup_id`):
//! - On a mapped window, GTK activates at once but keeps the id, and its
//!   next map would send the spent token again, which the compositor may
//!   answer by marking the window as demanding attention. So a mapped window
//!   sets it on its GDK window instead, which activates and keeps nothing.
//! - On a window that is not mapped yet, because the show the caller queued
//!   has not run, GTK keeps the id and activates with it when the window
//!   maps, then forgets it.

use gtk::prelude::*;
use tauri::{Runtime, WebviewWindow};

use crate::args::ActivationToken;
use crate::platform::{FocusBy, focus_by};

/// Focuses `window`, just shown, with `token` where [`focus_by`] says so.
/// GTK runs on the main thread, so with a token the work goes there and this
/// returns before it is done; errors are logged there.
pub fn focus<R: Runtime>(
    window: &WebviewWindow<R>,
    token: Option<&ActivationToken>,
) -> tauri::Result<()> {
    let Some(token) = token.cloned() else {
        return window.set_focus();
    };
    let handle = window.clone();
    window.run_on_main_thread(move || {
        if let Err(error) = focus_on_main_thread(&handle, &token) {
            tracing::warn!(%error, "could not focus the window");
        }
    })
}

fn focus_on_main_thread<R: Runtime>(
    window: &WebviewWindow<R>,
    token: &ActivationToken,
) -> tauri::Result<()> {
    let gtk_window = window.gtk_window()?;
    // The display GTK opened, not the environment: under GDK_BACKEND=x11 a
    // Wayland session runs Navaja through Xwayland, where X11 rules apply.
    let wayland = gtk_window.display().backend().is_wayland();
    match focus_by(Some(token), wayland) {
        FocusBy::Request => window.set_focus(),
        FocusBy::Token(token) => {
            // Never the token itself (args.rs).
            tracing::info!("focusing the window with the launcher's activation token");
            activate(&gtk_window, token);
            Ok(())
        }
    }
}

/// Sets `token` as the window's startup id (see the module docs).
fn activate(window: &gtk::ApplicationWindow, token: &ActivationToken) {
    match window.window().filter(|_| window.is_mapped()) {
        Some(surface) => surface.set_startup_id(token.as_str()),
        None => window.set_startup_id(token.as_str()),
    }
}
