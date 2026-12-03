//! The global shortcut: a key combination, recorded in Settings, that
//! toggles the main window from any app, the way `navaja --toggle` does.
//!
//! Registered from Rust only, through tauri-plugin-global-shortcut, on
//! Windows, macOS and X11. In a Wayland session the plugin is never added
//! and nothing is registered (ADR 0001, "Global shortcut"); the desktop
//! binds a shortcut to `navaja --toggle` instead (docs/wayland-shortcut.md).
//! The capability grants the webview none of the plugin's commands: the
//! webview only saves the combination through `settings_set`.

use std::str::FromStr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{Code, GlobalShortcut, Modifiers, Shortcut, ShortcutState};

use crate::platform::ShellPlatform;
use crate::state::AppState;

/// The modifiers a combination may use, in the order it spells them.
const MODIFIERS: [(&str, Modifiers); 4] = [
    ("Control", Modifiers::CONTROL),
    ("Alt", Modifiers::ALT),
    ("Shift", Modifiers::SHIFT),
    ("Super", Modifiers::SUPER),
];

/// The keys a combination may end with, as `KeyboardEvent.code` names them:
/// keys the global-hotkey crate maps on Windows, macOS and X11 alike. Not
/// Quote: global-hotkey 0.8 maps it on X11 to a keysym no keyboard has.
/// Not Escape or Tab, which the recorder uses itself.
/// `app/src/shell/hotkey.ts` keeps the same list.
const KEYS: &[&str] = &[
    "KeyA",
    "KeyB",
    "KeyC",
    "KeyD",
    "KeyE",
    "KeyF",
    "KeyG",
    "KeyH",
    "KeyI",
    "KeyJ",
    "KeyK",
    "KeyL",
    "KeyM",
    "KeyN",
    "KeyO",
    "KeyP",
    "KeyQ",
    "KeyR",
    "KeyS",
    "KeyT",
    "KeyU",
    "KeyV",
    "KeyW",
    "KeyX",
    "KeyY",
    "KeyZ",
    "Digit0",
    "Digit1",
    "Digit2",
    "Digit3",
    "Digit4",
    "Digit5",
    "Digit6",
    "Digit7",
    "Digit8",
    "Digit9",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "Space",
    "Enter",
    "Backspace",
    "Delete",
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Minus",
    "Equal",
    "BracketLeft",
    "BracketRight",
    "Backslash",
    "Semicolon",
    "Backquote",
    "Comma",
    "Period",
    "Slash",
];

/// The answer to a combination that is not one Navaja records. Never echoes
/// it, since it came from the webview.
const INVALID: &str = "That is not a key combination Navaja can use.";

/// The answer when the plugin could not start (logged at startup).
const UNAVAILABLE: &str = "Navaja could not set up global shortcuts on this computer.";

/// The answer when the OS refuses the combination, most often because
/// another app holds it. The old combination stays registered.
const REFUSED: &str = "The system would not give Navaja that combination; another app may use it. Your previous shortcut still works.";

/// Parses a saved combination: modifiers in [`MODIFIERS`] order, at least
/// one of Control, Alt or Super, then one key from [`KEYS`], joined by `+`,
/// such as `Control+Shift+KeyN`. Anything else is refused, so a bare key or
/// Shift+key, which would take typing away from every other app, can never
/// be registered.
pub fn parse(text: &str) -> Result<Shortcut, String> {
    let mut parts: Vec<&str> = text.split('+').collect();
    let key = parts.pop().ok_or_else(|| INVALID.to_owned())?;
    if !KEYS.contains(&key) {
        return Err(INVALID.to_owned());
    }
    let mut modifiers = Modifiers::empty();
    let mut next = 0;
    for part in parts {
        let found = MODIFIERS[next..]
            .iter()
            .position(|(name, _)| *name == part)
            .ok_or_else(|| INVALID.to_owned())?;
        modifiers |= MODIFIERS[next + found].1;
        next += found + 1;
    }
    if !modifiers.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER) {
        return Err(INVALID.to_owned());
    }
    let code = Code::from_str(key).map_err(|_| INVALID.to_owned())?;
    Ok(Shortcut::new(Some(modifiers), code))
}

/// What the app has registered with the OS. Locked across a whole
/// `settings_set`, so the registration and the saved settings never
/// disagree.
#[derive(Debug, Default)]
pub struct Hotkey {
    registered: Mutex<Option<Shortcut>>,
}

impl Hotkey {
    pub fn lock(&self) -> Registration<'_> {
        Registration(
            self.registered
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

pub struct Registration<'a>(MutexGuard<'a, Option<Shortcut>>);

impl Registration<'_> {
    /// Makes `wanted` (a saved combination, or `None`) the one registered
    /// combination. The new one is registered before the old one goes, so
    /// when the OS refuses it the old one still works and the error says so.
    /// In a Wayland session it only checks `wanted` and registers nothing.
    pub fn set<R: Runtime>(
        &mut self,
        app: &AppHandle<R>,
        wanted: Option<&str>,
    ) -> Result<(), String> {
        let wanted = wanted.map(parse).transpose()?;
        if !available() || *self.0 == wanted {
            return Ok(());
        }
        let Some(shortcuts) = app.try_state::<GlobalShortcut<R>>() else {
            // The plugin failed to start (logged by `init`).
            return match wanted {
                Some(_) => Err(UNAVAILABLE.to_owned()),
                None => Ok(()),
            };
        };
        if let Some(new) = wanted
            && let Err(error) = shortcuts.register(new)
        {
            tracing::warn!(%error, "the global shortcut was refused");
            // On X11 a refused register leaves its queued XUngrabKeys unsent:
            // the variants it did grab would hold the keys until the next
            // request (see `unregister`).
            #[cfg(target_os = "linux")]
            let _ = shortcuts.unregister(new);
            return Err(REFUSED.to_owned());
        }
        if let Some(old) = self.0.take() {
            unregister(&shortcuts, old);
        }
        *self.0 = wanted;
        tracing::info!(registered = wanted.is_some(), "global shortcut set");
        Ok(())
    }

    /// The combination registered now, to restore when a save fails.
    pub fn current(&self) -> Option<Shortcut> {
        *self.0
    }

    /// Puts back `previous` after a failed save. Best effort.
    pub fn restore<R: Runtime>(&mut self, app: &AppHandle<R>, previous: Option<Shortcut>) {
        if !available() || *self.0 == previous {
            return;
        }
        let Some(shortcuts) = app.try_state::<GlobalShortcut<R>>() else {
            return;
        };
        if let Some(now) = self.0.take() {
            unregister(&shortcuts, now);
        }
        if let Some(previous) = previous
            && shortcuts.register(previous).is_err()
        {
            tracing::warn!("could not restore the previous global shortcut");
            return;
        }
        *self.0 = previous;
    }
}

/// Unregisters `shortcut`, so the OS gives its keys back to other apps.
fn unregister<R: Runtime>(shortcuts: &GlobalShortcut<R>, shortcut: Shortcut) {
    if let Err(error) = shortcuts.unregister(shortcut) {
        tracing::warn!(%error, "could not unregister the old global shortcut");
    }
    // global-hotkey 0.8 on X11 queues the XUngrabKey without sending it, so
    // the keys would stay grabbed, and lost to every other app, until its next
    // request. A second unregister starts with a keyboard-mapping round trip,
    // which sends the queued ungrab; its own ungrab of keys no longer held
    // changes nothing.
    #[cfg(target_os = "linux")]
    let _ = shortcuts.unregister(shortcut);
}

/// Whether this session can have a global shortcut: Windows, macOS and X11,
/// not Wayland.
pub fn available() -> bool {
    crate::platform::shell().global_shortcut_available()
}

/// Adds the plugin, outside a Wayland session, and registers the saved
/// combination. A combination the OS refuses at startup is logged and left
/// saved; Settings can record another.
pub fn init<R: Runtime>(app: &AppHandle<R>, state: &AppState) {
    if !available() {
        tracing::info!("no global shortcut in a Wayland session");
        return;
    }
    let plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                on_press(app);
            }
        })
        .build();
    if let Err(error) = app.plugin(plugin) {
        tracing::warn!(%error, "no global shortcut");
        return;
    }
    let saved = state.settings.get().shortcut;
    if let Err(error) = state.hotkey.lock().set(app, saved.as_deref()) {
        tracing::warn!(%error, "the saved global shortcut was not registered");
    }
}

/// The shortcut was pressed: toggles the window through the same code as
/// `--toggle`, allowing for the focus the key grab itself takes on X11.
fn on_press<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<Arc<AppState>>();
    if let Err(error) = crate::window::toggle_from_shortcut(app, &state.window) {
        tracing::warn!(%error, "could not toggle the window from the global shortcut");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_canonical_combinations() {
        assert_eq!(
            parse("Control+Shift+KeyN"),
            Ok(Shortcut::new(
                Some(Modifiers::CONTROL | Modifiers::SHIFT),
                Code::KeyN
            ))
        );
        assert_eq!(
            parse("Alt+Space"),
            Ok(Shortcut::new(Some(Modifiers::ALT), Code::Space))
        );
        assert_eq!(
            parse("Control+Alt+Shift+Super+F12"),
            Ok(Shortcut::new(
                Some(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT | Modifiers::SUPER),
                Code::F12
            ))
        );
    }

    #[test]
    fn keeps_the_same_keys_as_the_recorder() {
        // app/src/shell/hotkey.test.ts checks the same count.
        assert_eq!(KEYS.len(), 71);
    }

    #[test]
    fn every_listed_key_parses() {
        for key in KEYS {
            assert!(parse(&format!("Control+{key}")).is_ok(), "{key}");
        }
    }

    #[test]
    fn refuses_what_would_take_typing_away() {
        for text in ["KeyN", "Shift+KeyN", "F5", "Shift+F5"] {
            assert_eq!(parse(text), Err(INVALID.to_owned()), "{text}");
        }
    }

    #[test]
    fn refuses_anything_else() {
        for text in [
            "",
            "+",
            "Control",
            "Control+",
            "Control+Shift",
            "Control+Escape",
            "Control+Tab",
            "Control+Quote",
            "Control+keyn",
            "control+KeyN",
            "Ctrl+KeyN",
            "Shift+Control+KeyN",
            "Control+Control+KeyN",
            "Control+KeyN+KeyM",
            "Control+ KeyN",
            "Control+KeyN\n",
            "CommandOrControl+KeyN",
        ] {
            assert_eq!(parse(text), Err(INVALID.to_owned()), "{text:?}");
        }
    }

    #[test]
    fn errors_never_echo_the_input() {
        let canary = "Control+canary-7f3a";
        assert!(!parse(canary).unwrap_err().contains("canary"));
    }
}
