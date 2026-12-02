//! The tray icon. Its menu lists tools whose metadata sets `tray: true`, so
//! a tool appears here without changing this file.
//!
//! - Windows: left click toggles the window; right click opens the menu.
//! - macOS: template icon, tinted by the system; click opens the menu.
//! - Linux (StatusNotifierItem): menu only, since click events don't arrive.
//!
//! The tray is built in `setup`, before the front end exists, so its items
//! start with English fallbacks. The front end sends `t()`'s text for each
//! item's key with `shell_ready`, and [`set_labels`] puts it in place.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use navaja_core::ToolMeta;
use tauri::image::Image;
use tauri::menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime};

use crate::state::AppState;
use crate::window::{self, Request};

const OPEN: &str = "open";
const SEARCH: &str = "search";
const QUIT: &str = "quit";
const TOOL: &str = "tool:";

/// What the fixed items show until the front end sends their text.
const OPEN_FALLBACK: &str = "Open Navaja";
const SEARCH_FALLBACK: &str = "Search tools…";
const QUIT_FALLBACK: &str = "Quit Navaja";

/// The longest text, in characters, that an item takes from the front end.
/// A longer one is ignored, and the item keeps its text.
const MAX_LABEL_CHARS: usize = 120;

// The tray icons, which `cargo xtask icons` makes from assets/brand/
// (GUIDELINES.md, "Tray icons"). [`icon_png`] picks one for the display.
#[cfg(target_os = "macos")]
const TEMPLATE: &[u8] = include_bytes!("../icons/tray/template.png");
#[cfg(target_os = "macos")]
const TEMPLATE_2X: &[u8] = include_bytes!("../icons/tray/template@2x.png");
#[cfg(any(windows, test))]
const COLOR_ICO: &[u8] = include_bytes!("../icons/tray/color.ico");
#[cfg(not(any(windows, target_os = "macos")))]
const COLOR_32: &[u8] = include_bytes!("../icons/tray/color-32.png");

#[cfg(any(windows, test))]
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The tray icon's PNG for a primary display at `scale` (1.0 is 100 %).
/// macOS: the 18 pt template image, @2x above 100 %; the system draws it
/// 18 points high either way.
#[cfg(target_os = "macos")]
fn icon_png(scale: f64) -> std::io::Result<&'static [u8]> {
    Ok(if scale > 1.0 { TEMPLATE_2X } else { TEMPLATE })
}

/// Windows: the `.ico`'s entry at the small-icon size for the display's
/// scale, so Windows draws it one to one instead of scaling a 32 px image
/// (spikes.md S2.3).
#[cfg(windows)]
fn icon_png(scale: f64) -> std::io::Result<&'static [u8]> {
    ico_entry(COLOR_ICO, small_icon_px(scale))
}

/// Linux: the 32 px PNG; the StatusNotifier host scales it to its panel.
#[cfg(not(any(windows, target_os = "macos")))]
fn icon_png(_scale: f64) -> std::io::Result<&'static [u8]> {
    Ok(COLOR_32)
}

/// The small-icon size Windows draws in the notification area at `scale`:
/// 16 px times the scale, so 16, 20, 24, 28 and 32 px from 100 to 200 %.
#[cfg(any(windows, test))]
fn small_icon_px(scale: f64) -> u32 {
    if !scale.is_finite() || scale < 1.0 {
        return 16;
    }
    // Clamped to 16-256 first, so the cast neither truncates nor wraps.
    (16.0 * scale).round().clamp(16.0, 256.0) as u32
}

/// The PNG of the `.ico` entry for `want` px: the smallest at least that
/// wide, or the widest if none is. `cargo xtask icons` writes every entry
/// as a PNG, which Tauri's `image-png` feature decodes.
#[cfg(any(windows, test))]
fn ico_entry(ico: &'static [u8], want: u32) -> std::io::Result<&'static [u8]> {
    let bad = |what: &str| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("tray .ico: {what}"),
        )
    };
    if ico.len() < 6 || ico[..4] != [0, 0, 1, 0] {
        return Err(bad("not an icon file"));
    }
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = 6 + 16 * index;
        let entry = ico
            .get(at..at + 16)
            .ok_or_else(|| bad("truncated directory"))?;
        let width = if entry[0] == 0 {
            256
        } else {
            u32::from(entry[0])
        };
        let length = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]);
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]);
        let start = usize::try_from(offset).map_err(|_| bad("entry offset"))?;
        let end = start
            .checked_add(usize::try_from(length).map_err(|_| bad("entry length"))?)
            .ok_or_else(|| bad("entry length"))?;
        let data = ico
            .get(start..end)
            .ok_or_else(|| bad("entry outside the file"))?;
        entries.push((width, data));
    }
    let chosen = entries
        .iter()
        .filter(|(width, _)| *width >= want)
        .min_by_key(|(width, _)| *width)
        .or_else(|| entries.iter().max_by_key(|(width, _)| *width))
        .ok_or_else(|| bad("no entries"))?;
    if !chosen.1.starts_with(PNG_SIGNATURE) {
        return Err(bad("entry is not a PNG; run cargo xtask icons"));
    }
    Ok(chosen.1)
}

/// The menu's tool items: `(menu id, label)` for each tool whose metadata
/// sets `tray: true`, in registration order. Pure, so the tests cover it
/// while no shipped tool sets `tray` yet.
pub fn tool_entries<'a>(metas: impl IntoIterator<Item = &'a ToolMeta>) -> Vec<(String, String)> {
    metas
        .into_iter()
        .filter(|meta| meta.tray)
        .map(|meta| (format!("{TOOL}{}", meta.id), meta.name.clone()))
        .collect()
}

/// What a menu item asks for.
#[derive(Debug, PartialEq, Eq)]
enum MenuAction {
    Quit,
    /// Show the window and open what the request names.
    Open(Request),
}

/// Reads a clicked item's menu id. `None` for an id this menu never sets.
fn menu_action(id: &str) -> Option<MenuAction> {
    match id {
        QUIT => Some(MenuAction::Quit),
        OPEN => Some(MenuAction::Open(Request::default())),
        SEARCH => Some(MenuAction::Open(Request {
            tool: None,
            palette: true,
            ..Request::default()
        })),
        _ => id.strip_prefix(TOOL).map(|tool| {
            MenuAction::Open(Request {
                tool: Some(tool.to_owned()),
                palette: false,
                ..Request::default()
            })
        }),
    }
}

/// The `t()` key that names a menu item's text: `shell.tray.<item>` for the
/// fixed items, `tool.<id>.name` for a tool (the key i18n.ts's scheme gives
/// tool names). `None` for an id this menu never sets.
fn label_key(id: &str) -> Option<String> {
    match id {
        OPEN => Some("shell.tray.open".to_owned()),
        SEARCH => Some("shell.tray.search".to_owned()),
        QUIT => Some("shell.tray.quit".to_owned()),
        _ => id
            .strip_prefix(TOOL)
            .map(|tool| format!("tool.{tool}.name")),
    }
}

/// One item's text: its menu id, its `t()` key, and what it shows now.
#[derive(Debug)]
struct Label {
    id: String,
    key: String,
    text: String,
}

/// What each menu item shows: the English fallback until the front end
/// sends its text. Pure, so the tests cover it without a tray.
#[derive(Debug)]
struct Labels(Vec<Label>);

impl Labels {
    /// The menu's items in menu order: the fixed ones, then `tools` as
    /// `tool_entries` built them, each with its fallback.
    fn new(tools: &[(String, String)]) -> Self {
        let fixed = [
            (OPEN, OPEN_FALLBACK),
            (SEARCH, SEARCH_FALLBACK),
            (QUIT, QUIT_FALLBACK),
        ];
        let items = fixed
            .into_iter()
            .chain(tools.iter().map(|(id, name)| (id.as_str(), name.as_str())));
        Self(
            items
                .filter_map(|(id, fallback)| {
                    Some(Label {
                        id: id.to_owned(),
                        key: label_key(id)?,
                        text: fallback.to_owned(),
                    })
                })
                .collect(),
        )
    }

    /// What the item with menu id `id` shows now.
    fn text(&self, id: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|label| label.id == id)
            .map(|label| label.text.as_str())
    }

    /// Takes the texts the front end sent, by `t()` key, and returns
    /// `(menu id, text)` for each item whose text changed. A key no item
    /// uses is ignored. An item keeps its text when its key is missing, or
    /// when the text sent is blank or longer than [`MAX_LABEL_CHARS`].
    fn apply(&mut self, sent: &HashMap<String, String>) -> Vec<(String, String)> {
        let mut changed = Vec::new();
        for label in &mut self.0 {
            let Some(text) = sent.get(&label.key) else {
                continue;
            };
            if text.trim().is_empty()
                || text.chars().count() > MAX_LABEL_CHARS
                || *text == label.text
            {
                continue;
            }
            label.text.clone_from(text);
            changed.push((label.id.clone(), label.text.clone()));
        }
        changed
    }
}

/// The tray menu's items, kept in Tauri's state so [`set_labels`] can change
/// their text in place, without rebuilding the menu.
struct TrayItems<R: Runtime> {
    labels: Mutex<Labels>,
    items: HashMap<String, MenuItem<R>>,
}

/// Puts the texts the front end sent with `shell_ready` on the tray menu's
/// items, keyed by `t()` key (see [`Labels::apply`]). Does nothing when
/// there is no tray. Logs a failed item without its text.
pub fn set_labels<R: Runtime>(app: &AppHandle<R>, sent: &HashMap<String, String>) {
    let Some(tray) = app.try_state::<TrayItems<R>>() else {
        return;
    };
    let changed = tray
        .labels
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .apply(sent);
    for (id, text) in changed {
        if let Some(item) = tray.items.get(&id)
            && let Err(error) = item.set_text(text)
        {
            tracing::warn!(%error, "setting a tray item's text failed");
        }
    }
}

/// `tools` are the entries `tool_entries` built from the registry.
pub fn create<R: Runtime>(
    app: &AppHandle<R>,
    state: &Arc<AppState>,
    tools: &[(String, String)],
) -> tauri::Result<()> {
    let labels = Labels::new(tools);
    let item = |id: &str| {
        let text = labels.text(id).unwrap_or_default();
        MenuItem::with_id(app, id, text, true, None::<&str>)
    };
    let open = item(OPEN)?;
    let search = item(SEARCH)?;
    let tool_items = tools
        .iter()
        .map(|(id, _)| item(id))
        .collect::<tauri::Result<Vec<_>>>()?;
    let separator = PredefinedMenuItem::separator(app)?;
    let tools_separator = PredefinedMenuItem::separator(app)?;
    let quit = item(QUIT)?;

    let mut items: Vec<&dyn IsMenuItem<R>> = vec![&open, &search];
    if !tool_items.is_empty() {
        items.push(&tools_separator);
        items.extend(tool_items.iter().map(|item| item as &dyn IsMenuItem<R>));
    }
    items.push(&separator);
    items.push(&quit);
    let menu = Menu::with_items(app, &items)?;

    let scale = app
        .primary_monitor()
        .ok()
        .flatten()
        .map_or(1.0, |monitor| monitor.scale_factor());
    let icon = Image::from_bytes(icon_png(scale)?)?;
    tracing::debug!(scale, width = icon.width(), "tray icon");

    TrayIconBuilder::with_id("main")
        .icon(icon)
        .icon_as_template(cfg!(target_os = "macos"))
        // The product name, which no translation changes, so it stays out
        // of `t()` like the start-failure view's heading in App.svelte.
        .tooltip("Navaja")
        .menu(&menu)
        .show_menu_on_left_click(!cfg!(windows))
        .on_menu_event({
            let state = Arc::clone(state);
            move |app, event| on_menu_event(app, &state, &event)
        })
        .on_tray_icon_event({
            let state = Arc::clone(state);
            move |tray, event| on_tray_icon_event(tray, &state, &event)
        })
        .build(app)?;

    let items = [open, search, quit]
        .into_iter()
        .chain(tool_items)
        .map(|item| (item.id().as_ref().to_owned(), item))
        .collect();
    app.manage(TrayItems {
        labels: Mutex::new(labels),
        items,
    });
    Ok(())
}

fn on_menu_event<R: Runtime>(app: &AppHandle<R>, state: &AppState, event: &MenuEvent) {
    let request = match menu_action(event.id().as_ref()) {
        Some(MenuAction::Quit) => {
            crate::quit(app, crate::QuitFrom::Tray);
            return;
        }
        Some(MenuAction::Open(request)) => request,
        None => return,
    };
    if let Err(error) = window::open(app, &state.window, &request) {
        tracing::warn!(%error, "tray action failed");
    }
}

fn on_tray_icon_event<R: Runtime>(tray: &TrayIcon<R>, state: &AppState, event: &TrayIconEvent) {
    if !cfg!(windows) {
        return;
    }
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
        && let Err(error) = window::toggle_from_tray(tray.app_handle(), &state.window)
    {
        tracing::warn!(%error, "tray toggle failed");
    }
}

#[cfg(test)]
mod tests {
    use navaja_core::{
        ActionMeta, Category, Ctx, GeneratorSpec, OutputKind, OutputSpec, Registry, Tool,
        ToolError, ToolId, UiSpec, Value,
    };

    use super::*;

    /// A tool that asks for a tray entry, which no shipped tool does yet.
    struct Pinned;

    impl Tool for Pinned {
        fn meta(&self) -> ToolMeta {
            ToolMeta {
                spec_version: navaja_core::SPEC_VERSION,
                id: ToolId::from_static("pinned"),
                name: "Pinned tool".into(),
                description: "Listed in the tray.".into(),
                category: Category::GENERATORS,
                keywords: vec![],
                icon: r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor"><path d="M4 12h16"/></svg>"#.into(),
                capabilities: vec![],
                actions: vec![ActionMeta::new("make", "Make")],
                tray: true,
                ui: UiSpec::Generator(GeneratorSpec {
                    action: "make".into(),
                    options: vec![],
                    outputs: vec![OutputSpec {
                        key: "text".into(),
                        label: "Text".into(),
                        format: OutputKind::Text,
                    }],
                    run_on_open: false,
                }),
            }
        }

        fn invoke(&self, _: &str, _: Value, _: &Ctx<'_>) -> Result<Value, ToolError> {
            Ok(serde_json::json!({ "text": "" }))
        }
    }

    /// The shipped tools plus `Pinned`, as `run` builds the registry.
    fn registry() -> Registry {
        let mut tools = navaja_tools::all();
        tools.push(Arc::new(Pinned));
        Registry::new(tools).unwrap()
    }

    /// Checked per tool, so a shipped tool that sets `tray` later keeps it
    /// passing.
    #[test]
    fn only_tray_tools_get_an_entry() {
        let registry = registry();
        let entries = tool_entries(registry.metas());
        assert!(
            entries.contains(&("tool:pinned".to_owned(), "Pinned tool".to_owned())),
            "{entries:?}"
        );
        for meta in registry.metas() {
            let id = format!("tool:{}", meta.id);
            let listed = entries.iter().filter(|(entry, _)| *entry == id).count();
            assert_eq!(listed, usize::from(meta.tray), "{}", meta.id);
        }
        assert_eq!(
            entries.len(),
            registry.metas().filter(|meta| meta.tray).count()
        );
    }

    #[test]
    fn an_entry_opens_its_tool() {
        let registry = registry();
        let entries = tool_entries(registry.metas());
        assert!(!entries.is_empty());
        for (id, label) in &entries {
            let Some(MenuAction::Open(Request {
                tool: Some(tool),
                palette: false,
                activation_token: None,
            })) = menu_action(id)
            else {
                panic!("{id} does not open a tool");
            };
            let meta = registry.meta(&tool).expect("a registered tool");
            assert!(meta.tray, "{tool}");
            assert_eq!(&meta.name, label);
        }
    }

    #[test]
    fn fixed_items_and_unknown_ids() {
        assert_eq!(menu_action(QUIT), Some(MenuAction::Quit));
        assert_eq!(
            menu_action(OPEN),
            Some(MenuAction::Open(Request::default()))
        );
        assert_eq!(
            menu_action(SEARCH),
            Some(MenuAction::Open(Request {
                tool: None,
                palette: true,
                ..Request::default()
            }))
        );
        // Ids the menu never sets, a bare tool id among them.
        for id in ["pinned", "", "tools:pinned"] {
            assert_eq!(menu_action(id), None, "{id:?}");
        }
    }

    fn sent(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
            .collect()
    }

    #[test]
    fn every_item_has_a_key_in_the_i18n_scheme() {
        assert_eq!(label_key(OPEN).as_deref(), Some("shell.tray.open"));
        assert_eq!(label_key(SEARCH).as_deref(), Some("shell.tray.search"));
        assert_eq!(label_key(QUIT).as_deref(), Some("shell.tray.quit"));
        assert_eq!(
            label_key("tool:pinned").as_deref(),
            Some("tool.pinned.name")
        );
        for id in ["pinned", "", "tools:pinned"] {
            assert_eq!(label_key(id), None, "{id:?}");
        }
    }

    /// The front end sends the fixed items' keys from tray.ts; a key renamed
    /// on one side only would leave that item in English for good.
    #[test]
    fn the_front_end_sends_the_fixed_keys() {
        let front_end = include_str!("../../src/lib/tray.ts");
        for id in [OPEN, SEARCH, QUIT] {
            let key = label_key(id).unwrap();
            assert!(front_end.contains(&format!("'{key}'")), "{key}");
        }
        for fallback in [OPEN_FALLBACK, SEARCH_FALLBACK, QUIT_FALLBACK] {
            assert!(front_end.contains(&format!("'{fallback}'")), "{fallback}");
        }
    }

    #[test]
    fn the_menu_keeps_its_fallbacks_until_the_front_end_sends_labels() {
        let registry = registry();
        let tools = tool_entries(registry.metas());
        let labels = Labels::new(&tools);
        assert_eq!(labels.text(OPEN), Some("Open Navaja"));
        assert_eq!(labels.text(SEARCH), Some("Search tools…"));
        assert_eq!(labels.text(QUIT), Some("Quit Navaja"));
        assert_eq!(labels.text("tool:pinned"), Some("Pinned tool"));
        assert_eq!(labels.0.len(), 3 + tools.len());
    }

    #[test]
    fn the_menu_takes_the_labels_the_front_end_sends() {
        let registry = registry();
        let mut labels = Labels::new(&tool_entries(registry.metas()));
        let changed = labels.apply(&sent(&[
            ("shell.tray.open", "Abrir Navaja"),
            ("shell.tray.search", "Buscar herramientas…"),
            ("shell.tray.quit", "Salir de Navaja"),
            ("tool.pinned.name", "Herramienta fijada"),
        ]));
        assert_eq!(
            changed,
            [
                ("open", "Abrir Navaja"),
                ("search", "Buscar herramientas…"),
                ("quit", "Salir de Navaja"),
                ("tool:pinned", "Herramienta fijada"),
            ]
            .map(|(id, text)| (id.to_owned(), text.to_owned()))
        );
        assert_eq!(labels.text(OPEN), Some("Abrir Navaja"));
        assert_eq!(labels.text(SEARCH), Some("Buscar herramientas…"));
        assert_eq!(labels.text(QUIT), Some("Salir de Navaja"));
        assert_eq!(labels.text("tool:pinned"), Some("Herramienta fijada"));
        // The same texts again change nothing.
        assert!(
            labels
                .apply(&sent(&[("shell.tray.open", "Abrir Navaja")]))
                .is_empty()
        );
    }

    #[test]
    fn missing_blank_or_oversized_texts_keep_the_current_text() {
        let registry = registry();
        let mut labels = Labels::new(&tool_entries(registry.metas()));
        let long = "x".repeat(MAX_LABEL_CHARS + 1);
        let changed = labels.apply(&sent(&[
            ("shell.tray.open", ""),
            ("shell.tray.search", "  "),
            ("shell.tray.quit", &long),
            // Keys no item uses, a menu id among them.
            ("tool.uuid.name", "UUID"),
            ("quit", "Quit"),
        ]));
        assert!(changed.is_empty(), "{changed:?}");
        assert_eq!(labels.text(OPEN), Some("Open Navaja"));
        assert_eq!(labels.text(SEARCH), Some("Search tools…"));
        assert_eq!(labels.text(QUIT), Some("Quit Navaja"));
        assert_eq!(labels.text("tool:pinned"), Some("Pinned tool"));

        let exactly = "y".repeat(MAX_LABEL_CHARS);
        let changed = labels.apply(&sent(&[("shell.tray.quit", &exactly)]));
        assert_eq!(changed, [("quit".to_owned(), exactly)]);
    }

    #[test]
    fn small_icon_follows_the_display_scale() {
        for (scale, px) in [
            (1.0, 16),
            (1.25, 20),
            (1.5, 24),
            (1.75, 28),
            (2.0, 32),
            (2.5, 40),
            (3.0, 48),
            (0.5, 16),
            (f64::NAN, 16),
            (100.0, 256),
        ] {
            assert_eq!(small_icon_px(scale), px, "scale {scale}");
        }
    }

    #[test]
    fn tray_ico_has_a_png_for_each_scale() {
        for (want, got) in [
            (16, 16),
            (20, 20),
            (24, 24),
            (28, 28),
            (32, 32),
            (40, 40),
            (48, 48),
            (18, 20),
            (12, 16),
            (64, 48),
        ] {
            let png = ico_entry(COLOR_ICO, want).unwrap();
            let image = Image::from_bytes(png).unwrap();
            assert_eq!(
                (image.width(), image.height()),
                (got, got),
                "asked for {want} px"
            );
        }
    }

    #[test]
    fn a_broken_ico_is_an_error() {
        assert!(ico_entry(b"not an icon", 16).is_err());
        assert!(ico_entry(&[0, 0, 1, 0, 0, 0], 16).is_err());
        // One entry that points past the end of the file.
        static PAST_END: [u8; 22] = [
            0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 100, 0, 0, 0, 22, 0, 0, 0,
        ];
        assert!(ico_entry(&PAST_END, 16).is_err());
    }
}
