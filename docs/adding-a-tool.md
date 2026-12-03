# Adding a tool

A new text tool is **one new folder plus one registration line**. It needs no TypeScript and no changes to the shell. This page covers the folder layout, the rules a tool follows, and what a tool PR may touch. The design behind it is in [architecture.md](architecture.md) §3-§4.

## 1. Create the folder

Copy the tool closest to yours to `tools/<id>/`: [`tools/base64/`](../tools/base64/), the `Transform` walked through in §3 and §5, or [`tools/uuid/`](../tools/uuid/), the reference `Generator`.

```
tools/<id>/
├── mod.rs      # the tool: metadata + logic
├── icon.svg    # 24×24, currentColor strokes
└── tests.rs    # unit tests (declared with `#[cfg(test)] mod tests;` in mod.rs)
```

**Choosing `<id>`:**
- It must match `[a-z][a-z0-9_]*` and be at most 64 bytes.
- It equals the folder name.
- It is permanent: settings and translations are keyed by it.
- Ids containing `__` are reserved for extensions, and `core` is reserved for the host.
- It can't be a Rust keyword or reserved word, such as `type`, `match`, `ref`, `box`, `try` or `gen`. `register_tools!` declares `mod <id>;`, which doesn't compile for a keyword, and the raw form `r#type` doesn't match the folder name.

**`icon.svg`** follows "Tool icons" in [GUIDELINES.md](../assets/brand/GUIDELINES.md#tool-icons-toolsidiconsvg). The registry rejects an icon that breaks these rules ([`icon.rs`](../crates/navaja-core/src/icon.rs)):
- The root is `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">`.
- **Elements:** `svg`, `g`, `path`, `circle`, `ellipse`, `rect`, `line`, `polyline`, `polygon`.
- **Attributes:** only the geometry and paint attributes listed in `icon.rs`, such as `d`, `points`, `fill`, `stroke-width`, `opacity` and `transform`. `fill` and `stroke` are `none` or `currentColor`. No `style`, `class`, `href` or event attributes.
- No text and no processing instructions; at most 8 KiB and 128 nodes.

Base64's `icon.svg`:

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
  <rect x="3" y="4" width="18" height="16" rx="2"/>
  <path d="M7 9.5h3.5M7 14.5h3.5M14 8v8M17 8v8"/>
</svg>
```

## 2. Register it

Add one line, `<id>,`, to `register_tools!` in [`tools/lib.rs`](../tools/lib.rs). Base64's line is `base64,`, and the order below puts it first:

```rust
register_tools! {
    base64,
    hash,
    json,
    jwt,
    url,
    uuid,
}
```

- **Order:** byte by byte, as Rust sorts `&str`. A prefix comes first, then digits, then `_`, then letters: `json`, `json5`, `json_path`, `jsonl`.
- [`registry_test.rs`](../tools/registry_test.rs) fails if a folder with a `mod.rs` is missing from the list, or if the list is out of order.
- `tool-gate` (§5) accepts only added lines that read exactly `<id>,`, one per new tool. Don't add a comment to the line or edit any other line.

## 3. Write `mod.rs`

[`tools/base64/mod.rs`](../tools/base64/mod.rs) as merged: a `Transform` with two modes, a `Choice` and a `Toggle` that apply to one mode, a `Text` and a `Binary` output, and three error codes. To start your tool from it, copy `tools/base64/` and rename the id in `ToolId::from_static`, the `base64.` prefix of each error code, and `Base64Tool`.

```rust
//! Base64: encodes text with the standard or URL-safe alphabet, with or
//! without padding, and decodes any of those variants. Decoded bytes that are
//! not UTF-8 come back as Binary, with their hex (architecture §8).

use std::borrow::Cow;
use std::sync::LazyLock;

use data_encoding::{BASE64, BASE64_NOPAD, BASE64URL, BASE64URL_NOPAD, Encoding};
use navaja_core::{
    ActionMeta, BinaryValue, Category, Choice, Control, Ctx, ErrorCode, InputSpec, OptionSpec,
    OutputKind, OutputSpec, SPEC_VERSION, Tool, ToolError, ToolId, ToolMeta, TransformSpec, UiSpec,
    Value, typed,
};
use serde::Deserialize;
use serde_json::json;

pub(crate) const TOOL: Base64Tool = Base64Tool;

pub(crate) struct Base64Tool;

const INVALID_CHARACTER: ErrorCode = ErrorCode::from_static("base64.invalid_character");
const INVALID_LENGTH: ErrorCode = ErrorCode::from_static("base64.invalid_length");
const BAD_PADDING: ErrorCode = ErrorCode::from_static("base64.bad_padding");

/// Input bytes encoded between two `ctx.check()` calls: a multiple of 3, so
/// no chunk but the last needs padding.
const ENCODE_CHUNK: usize = 3 * 256 * 1024;

/// Base64 characters decoded between two `ctx.check()` calls: a multiple of
/// 4, so every chunk but the last decodes to whole bytes.
const DECODE_CHUNK: usize = 4 * 256 * 1024;

/// Input bytes scanned for whitespace between two `ctx.check()` calls.
const SCAN_CHUNK: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Alphabet {
    #[default]
    Standard,
    UrlSafe,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    input: String,
    #[serde(default)]
    alphabet: Alphabet,
    #[serde(default = "padded")]
    padding: bool,
}

fn padded() -> bool {
    true
}

/// Decodes either alphabet, even mixed: `-` and `_` read as `+` and `/`.
/// Padding is checked and stripped before this runs, and the unused low bits
/// of the last character are not checked, as browsers' `atob` and most
/// decoders do.
static DECODER: LazyLock<Encoding> = LazyLock::new(|| {
    let mut spec = BASE64_NOPAD.specification();
    spec.translate.from.push_str("-_");
    spec.translate.to.push_str("+/");
    spec.check_trailing_bits = false;
    spec.encoding().expect("a valid Base64 specification")
});

impl Tool for Base64Tool {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("base64"),
            name: "Base64".into(),
            description: "Encodes text as Base64, standard or URL-safe, and decodes any \
                          variant."
                .into(),
            category: Category::ENCODERS,
            keywords: [
                "b64",
                "base64url",
                "atob",
                "btoa",
                "url-safe",
                "encode",
                "decode",
            ]
            .map(String::from)
            .to_vec(),
            icon: include_str!("icon.svg").into(),
            capabilities: vec![],
            actions: vec![
                ActionMeta::new("encode", "Encode"),
                ActionMeta::new("decode", "Decode"),
            ],
            tray: false,
            ui: UiSpec::Transform(TransformSpec {
                modes: vec!["encode".into(), "decode".into()],
                input: InputSpec {
                    lang: None,
                    placeholder: Some("Paste text, or Base64 to decode".into()),
                },
                options: vec![
                    OptionSpec {
                        key: "alphabet".into(),
                        label: "Alphabet".into(),
                        control: Control::Choice {
                            choices: vec![
                                Choice::new("standard", "Standard (+ /)"),
                                Choice::new("url_safe", "URL-safe (- _)"),
                            ],
                            default: "standard".into(),
                        },
                        modes: vec!["encode".into()],
                    },
                    OptionSpec {
                        key: "padding".into(),
                        label: "Padding (=)".into(),
                        control: Control::Toggle { default: true },
                        modes: vec!["encode".into()],
                    },
                ],
                outputs: vec![
                    OutputSpec {
                        key: "text".into(),
                        label: "Result".into(),
                        format: OutputKind::Text,
                    },
                    OutputSpec {
                        key: "bytes".into(),
                        label: "Bytes".into(),
                        format: OutputKind::Binary,
                    },
                ],
                live: true,
            }),
        }
    }

    fn invoke(&self, action: &str, input: Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
        let input: Input = typed(input)?;
        ctx.check()?;
        match action {
            "encode" => {
                let text = encode(input.input.as_bytes(), input.alphabet, input.padding, ctx)?;
                Ok(json!({ "text": text, "bytes": null }))
            }
            "decode" => match String::from_utf8(decode(&input.input, ctx)?) {
                Ok(text) => Ok(json!({ "text": text, "bytes": null })),
                Err(not_utf8) => {
                    let bytes = BinaryValue::from_bytes(not_utf8.as_bytes());
                    Ok(json!({ "text": null, "bytes": bytes }))
                }
            },
            _ => unreachable!("the registry passes only declared actions"),
        }
    }
}

fn encode(
    bytes: &[u8],
    alphabet: Alphabet,
    padding: bool,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let encoding = match (alphabet, padding) {
        (Alphabet::Standard, true) => &BASE64,
        (Alphabet::Standard, false) => &BASE64_NOPAD,
        (Alphabet::UrlSafe, true) => &BASE64URL,
        (Alphabet::UrlSafe, false) => &BASE64URL_NOPAD,
    };
    let mut out = String::with_capacity(encoding.encode_len(bytes.len()));
    for chunk in bytes.chunks(ENCODE_CHUNK) {
        ctx.check()?;
        encoding.encode_append(chunk, &mut out);
    }
    Ok(out)
}

/// Decodes standard or URL-safe Base64, padded or not. ASCII whitespace
/// anywhere is skipped, so wrapped (MIME, PEM) Base64 decodes too.
fn decode(text: &str, ctx: &Ctx<'_>) -> Result<Vec<u8>, ToolError> {
    let symbols = without_whitespace(text.as_bytes(), ctx)?;
    let data_len = symbols.len() - symbols.iter().rev().take_while(|&&b| b == b'=').count();
    let data = &symbols[..data_len];
    let found = symbols.len() - data_len;
    let expected = (4 - data_len % 4) % 4;

    // A bad character says more than a bad length, so it is reported first.
    if (data_len % 4 == 1 || (found > 0 && found != expected))
        && let Some(at) = data.iter().position(|&b| !is_symbol(b))
    {
        return Err(invalid_character(text, at));
    }

    // Two to four characters make a group; one alone can't hold a byte.
    if data_len % 4 == 1 {
        let (line, column) = place(text, data_len - 1);
        return Err(ToolError::new(
            INVALID_LENGTH,
            format!(
                "The Base64 ends with a single character in its last group, at line {line}, \
                 column {column}; a character is missing or extra."
            ),
        )
        .with_details(json!({ "line": line, "column": column })));
    }
    if found > 0 && found != expected {
        let (line, column) = place(text, data_len);
        return Err(ToolError::new(
            BAD_PADDING,
            format!(
                "The padding at line {line}, column {column} has {found} \"=\" but this Base64 \
                 needs {expected}."
            ),
        )
        .with_details(json!({
            "line": line,
            "column": column,
            "expected": expected,
            "found": found,
        })));
    }

    let mut out = Vec::with_capacity(data_len / 4 * 3 + 2);
    for (index, chunk) in data.chunks(DECODE_CHUNK).enumerate() {
        ctx.check()?;
        let start = out.len();
        let len = DECODER
            .decode_len(chunk.len())
            .expect("the length was checked above");
        out.resize(start + len, 0);
        if let Err(partial) = DECODER.decode_mut(chunk, &mut out[start..]) {
            return Err(invalid_character(
                text,
                index * DECODE_CHUNK + partial.error.position,
            ));
        }
    }
    Ok(out)
}

fn is_symbol(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_')
}

fn invalid_character(text: &str, symbol: usize) -> ToolError {
    let (line, column) = place(text, symbol);
    ToolError::new(
        INVALID_CHARACTER,
        format!("The character at line {line}, column {column} is not Base64."),
    )
    .with_details(json!({ "line": line, "column": column }))
}

/// The input without ASCII whitespace, borrowed when it has none.
fn without_whitespace<'a>(bytes: &'a [u8], ctx: &Ctx<'_>) -> Result<Cow<'a, [u8]>, ToolError> {
    if !bytes.iter().any(u8::is_ascii_whitespace) {
        return Ok(Cow::Borrowed(bytes));
    }
    let mut kept = Vec::with_capacity(bytes.len());
    for chunk in bytes.chunks(SCAN_CHUNK) {
        ctx.check()?;
        kept.extend(chunk.iter().filter(|b| !b.is_ascii_whitespace()));
    }
    Ok(Cow::Owned(kept))
}

/// The 1-based line and column (in UTF-16 code units, as the editor counts)
/// of the `symbol`th character that is not whitespace, or of the end of the
/// text when there are fewer.
fn place(text: &str, symbol: usize) -> (usize, usize) {
    let mut seen = 0;
    let mut offset = text.len();
    for (at, byte) in text.bytes().enumerate() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if seen == symbol {
            offset = at;
            break;
        }
        seen += 1;
    }
    // Errors are reported at the first bad character, and everything before
    // it is ASCII, so this only matters if that ever changes.
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = before.matches('\n').count() + 1;
    let column = before[line_start..].encode_utf16().count() + 1;
    (line, column)
}

#[cfg(test)]
mod tests;
```

For a `Generator`, start from [`tools/uuid/mod.rs`](../tools/uuid/mod.rs). It imports `GeneratorSpec` instead of `TransformSpec` and `InputSpec`, and `Choice` for its choice options.

**In `invoke`:**
- **Order:** `typed()` first, then checks that need no work, then `ctx.check()`, then the work.
- **Long work:** `encode` and `decode` call `ctx.check()` once per chunk (`ENCODE_CHUNK`, `DECODE_CHUNK`, `SCAN_CHUNK`), so a large input can be cancelled part way.
- **Outputs:** each branch returns both declared keys, with `null` for the one it leaves empty (see Outputs below).
- **Actions:** `Registry::run` answers an undeclared action with `core.unknown_action` and never calls `invoke`, so `action` is always a declared id. A one-action tool can ignore it, as uuid does. A `match` needs its fallback arm only for the compiler.

### Metadata

The top-level `ToolMeta` fields. `Registry::new` rejects a tool that breaks a rule below ([`registry.rs`](../crates/navaja-core/src/registry.rs)).

| Field | Meaning |
|---|---|
| `spec_version`, `id` | `SPEC_VERSION`, and the id from §1. |
| `name`, `description` | English fallbacks, not empty. The app shows `tool.<id>.name` and `tool.<id>.description` when a translation exists. |
| `category` | `Category::ENCODERS`, `FORMATTERS`, `GENERATORS` or `SYSTEM`. Any other `[a-z][a-z0-9_]*` id is accepted, but the app shows it as a group labelled with the raw id, after the built-in ones. Adding a category is a `host-change` PR. |
| `keywords` | Extra search terms, each non-empty and lower case. Search already matches the name, the id and the category label, so add other words, like uuid's `guid`. `registry_test.rs` checks that searching "uid" still ranks uuid first, so a name or keyword that contains "uid" can fail it. |
| `capabilities` | The host services the tool uses, such as `Capability::PROCESS_INSPECT`. Empty for a text tool. |
| `tray` | `true` lists the tool in the tray menu, labelled with `name`. |
| `icon` | `include_str!("icon.svg").into()`, checked as in §1. |
| `actions` | `ActionMeta::new(id, label)`, plus `.destructive()` when the shell must ask before running it. At least one; ids follow the id grammar and are unique; each must be reachable from `ui`. |
| `ui` | See below. |

### Choosing the UI

| `UiSpec` | Use it for | What you write |
|---|---|---|
| `Transform` | Input → outputs, with modes (encode/decode, format/minify) | Nothing in TypeScript |
| `Generator` | Options → output, no input (UUID) | Nothing in TypeScript |
| `Custom { view }` | Interactive tools the generic views can't express (the port inspector) | `ui/View.svelte` and `ui/i18n/en.ts` in the tool folder; `view` equals the id |

Prefer `Transform` or `Generator`. A custom view needs a reason in the PR.

The app renders a `Transform` with `TransformView` ([`app/src/generic/TransformView.svelte`](../app/src/generic/TransformView.svelte)): the modes as one choice, labelled `tool.<id>.action.<mode>`, the current mode's options, the input in the editor and each output through `OutputView`. A destructive mode runs only after `ConfirmDialog` asks, from Run, and never live.

Besides `options` and `outputs` (below), the specs have these fields:

| Field | Meaning |
|---|---|
| `modes` (Transform) | Action ids, shown as modes; the first is the default. Every declared action must be a mode. |
| `input` (Transform) | `InputSpec { lang, placeholder }`: an editor language hint such as `json` (`None` for plain text) and the placeholder. The pasted text reaches `invoke` as a string under the key `input`. |
| `live` (Transform) | Re-run 150 ms after the last change to the input, the mode or an option, while the input is up to 1 MB (the editor's language band). Larger input, and a spec that isn't live, runs from Run. Emptying the input clears the outputs instead of running. A live mode can't be `destructive`. |
| `action` (Generator) | The tool's one action. It can't be `destructive`, because the generator view has no confirmation step. |
| `run_on_open` (Generator) | Run once with the default options when the tool opens. |

### Options

Each `OptionSpec` becomes one key of the input object:
- **`key`:** `[a-z][a-z0-9_]*`, unique, never `input` or `file` (reserved). It must equal the serde field name in your `Input` struct.
- **`label`:** the English fallback.
- **`control`:** one of the controls below.
- **`modes`:** for a `Transform`, the modes the option applies to; empty means all. Leave it empty for a `Generator`; the registry rejects anything else.

| `Control` | Value sent | The registry requires |
|---|---|---|
| `Toggle { default }` | bool | nothing more |
| `Choice { choices, default }` | the `value` of one `Choice::new(value, label)` | non-empty, unique values that include `default` |
| `Integer { min, max, default }` | an integer (`i64` in the spec) | `min <= default <= max`, all within ±(2^53-1) |
| `Text { default, limit }` | a string; `limit` is its maximum length in characters | `default` within `limit` |

- **What the view sends:** every option that applies to the current mode, starting at its default ([`options.ts`](../app/src/generic/options.ts)). Options for other modes are left out.
- **The registry checks the bounds:** before `invoke`, `Registry::run` refuses an `Integer` outside `min..=max` and a `Text` longer than `limit` characters, for every option that applies to the action: all of a `Generator`'s, and a `Transform`'s whose `modes` is empty or holds the mode. The refusal is `core.invalid_input`, names the option by its label, never repeats the value, and carries `{ key, min, max }` or `{ key, limit }` in `details`. So `invoke` can rely on these bounds (§4).
- **Nothing clamps:** a value out of bounds is refused, never moved into range. The view also applies `min`, `max` and `limit` through HTML form validation, so the generic views rarely send one; custom views and other callers can. HTML `maxlength` counts UTF-16 units, so for text outside the BMP the view stops earlier than the registry.
- **Integer type:** deserialize into any integer type that holds `min..=max` (uuid uses `u32`). A number that doesn't fit the type fails `typed()` with `core.invalid_input`.
- **Defaults:** each default lives twice, in the `Control` (what the view sends) and in the serde default (used when the key is missing: options outside the current mode, and tests that send `{}`). Nothing checks that the two agree, so tie them together:
  - `Integer`: one const for both: the `Control`'s `default`, and the function named in `#[serde(default = "...")]`.
  - `Choice`: deserialize into an enum with `#[serde(rename_all = "snake_case")]`, whose `#[default]` variant is the `Control`'s default, and give the field `#[serde(default)]`. Base64's `Alphabet` does this: `Standard` is the default variant, and `"standard"` the default choice.
  - `Toggle`: `#[serde(default)]` gives `false`. A default of `true` needs `#[serde(default = "...")]` with a function that returns `true`, like Base64's `padded`.
  - `Text`: `#[serde(default)]` gives an empty string. Any other default needs a const and `#[serde(default = "...")]`, as for an `Integer`.

### Writing a custom view

The shell loads `tools/<id>/ui/View.svelte` and passes it `ViewProps` from `$lib/view-kit`. A view may import only (architecture §4):
- its own files, through relative paths that stay inside `tools/<id>/ui/`;
- `svelte` and its browser subpaths, but not `svelte/internal`, `svelte/compiler`, `svelte/server` or `svelte/renderer`;
- `$lib/view-kit`, the shell's API for views: `t`, `runTool`, `copyText`, `CopyButton`, `ConfirmDialog`, `ToolIcon`, `OUTPUT_ATTRIBUTE` and their types;
- generated types from `$bindings/<name>`.

Put `OUTPUT_ATTRIBUTE` (`data-output`) on every element that shows tool output, so the shell sends a native copy (Ctrl/Cmd+C or the context menu) whose selection touches it through Rust, like `copyText`, with the markers that keep it out of clipboard history (architecture §5, Clipboard). A copy from a text field stays native, so don't show output in one.

The view renders inside the shell's main pane, so F6 reaches it (architecture §6). If it has panes of its own, such as a table and a details panel, mark each with `data-pane` and F6 moves through them in page order. Give a pane that may hold nothing focusable a name, such as `role="group"` with an `aria-label`, since F6 then focuses the pane itself.

Ask through `ConfirmDialog` before the view runs a destructive action, as the generic views do: `bind:open`, a `title` that asks the question, a `description` of what can't be undone, a `confirmLabel` that names the action, and `onconfirm`, which runs it. Pass the control that opened the dialog as `returnFocus`, so focus goes back to it. Esc and Cancel close the dialog without running anything, and focus starts on Cancel.

Its tests (`*.test.ts` and `*.spec.ts` files in `ui/`, which Vitest runs) may also import `vitest`, `@testing-library/svelte`, `@tauri-apps/api/mocks` and `$lib/view-kit/testing`. Call `await expectNoAxeViolations()` from `$lib/view-kit/testing` once the view has rendered, and again for each state it can show (an error, an open dialog), so axe checks it (architecture §6). They import `vi` by that name (`import { vi } from 'vitest'`), use it only as `vi.<name>`, and call `vi.mock`, `vi.importActual` and Vitest's other calls that take a module directly, so the check can read the module each one takes.

`ui/` holds only scripts ESLint lints (`.js`, `.mjs`, `.cjs`, `.jsx`, `.ts`, `.mts`, `.cts`, `.tsx`, `.svelte`) and the assets `.css`, `.svg`, `.json`, `.png` and `.webp`, with lower-case extensions. It has no `node_modules` folder, and nothing in the tool folder is a symbolic link, a submodule, a `package.json` or a `tsconfig.json`. Paths keep the exact case of `tools/` and `ui/`. ESLint would never see any other file, but Vite would still bundle it, and Vite reads those two to resolve imports.

`pnpm check`, `pnpm lint` and `pnpm test` must pass (§5). `pnpm check` runs svelte-check over `ui/`, with warnings as errors. `pnpm lint` checks the files in `ui/`, these imports and the Prettier formatting of `ui/`, CSS and JSON included (`pnpm format` fixes the formatting). A comment can't turn the check off, and `import.meta.glob`, a computed `import()`, JSX or a `@jsxImportSource` comment is an error. If a view needs something else from the shell, add it to `$lib/view-kit` in a `host-change` PR first.

CSS is not checked: ESLint reads neither `<style>` blocks nor `.css` files. A view's CSS `@import` and `url()` must also stay inside `tools/<id>/ui/`, and so must Tailwind's `@reference`, `@plugin` and `@config`, which the app's Tailwind build reads. Review checks them. `@plugin` and `@config` load JavaScript and run it in Node at build time, so review reads that code too.

### Outputs

Each output in the spec has a `key` and a format. `invoke` returns one JSON object containing every declared key, with no extra keys. Use `null` when there is nothing to show. With debug assertions (the default for `cargo test`), the registry rejects any other shape with `core.invalid_output`; each value must round-trip exactly through its payload type.

| Format | Value |
|---|---|
| `Text`, `Code { lang }` | string |
| `KeyValue` | an array of `navaja_core::KeyValueRow`: `key` and `value` strings; `secret`, a bool, always present; `note`, a string, left out when there is none, never `null` |
| `Diagnostics` | an array of `navaja_core::Diagnostic`: `severity` (`"error"`, `"warning"` or `"info"`); `code`, one of your `<id>.*` codes; `message`, a string; `line` and `column` (1-based, the column in UTF-16 code units) and `details`, each always present, `null` when unknown |
| `Binary` | `{ len, hex }` (`BinaryValue::from_bytes`) |

- **Build these values from the types,** such as a `Vec<KeyValueRow>` passed to `serde_json::to_value`, rather than writing the JSON by hand. The registry checks that each value survives a round trip through its type unchanged, so a missing field, an extra one or `"note": null` fails.
- **`null`** stands for a whole output with nothing to show, never for one field of a row.
- **A wrong shape** fails with `core.invalid_output` and "output `<key>` does not match its format". The message names the output, not the field, and only debug builds check it.

## 4. Rules every tool follows

These are enforced by lints, cargo-deny, `registry_test.rs` and review:

- **Pure and synchronous.**
  - Never print, prompt, start an async runtime or open a connection.
  - Never take a file path; v1 text tools work on pasted text.
- **Errors carry stable codes:** `<id>.<snake_case>`, or `core.invalid_input` (from `typed()`, and from the registry's bounds check) and `core.cancelled` (from `ctx.check()`). Diagnostics use `<id>.*` codes.
  - Write each code as an `ErrorCode::from_static("<id>.<name>")` literal, spelled exactly so, in a const such as `const BAD_PADDING: ErrorCode = ErrorCode::from_static("base64.bad_padding");`. `registry_test.rs` finds codes by searching your folder for that text; a code built any other way is checked only when it comes back through the registry in a debug build (`run_single` in a test, or `pnpm dev`).
  - Build the error with `ToolError::new(CODE, message)`, adding `.with_details(json!({ … }))` for structured facts such as ranges and positions.
  - The message is an English fallback that **never repeats the input**: no "invalid token `eyJ…`".
- **Parse input with `typed()`** on a `#[serde(deny_unknown_fields)]` struct. Never use maps keyed by user content.
- **Rely on the declared bounds; check the rest yourself.** The registry checks `Integer` bounds and `Text` limits in one place (§3), so every tool gets them and none can forget, and the spec stays their single source: don't repeat that check in `invoke`. It checks nothing else. `typed()` refuses wrong types and unknown keys, and anything more your tool needs, such as a bound that depends on another option or the shape of a text, is yours: return your own code with the facts in `details`. Only a direct call to `invoke` skips the registry; the app never makes one, and `registry_test.rs` does only with its junk input.
- **Call `ctx.check()` before any side effect** and periodically in long loops (uuid checks every 1,024 items).
- **`registry_test.rs` probes every action:**
  - **Junk input:** it calls `invoke` directly with a cancelled `Ctx` and `{"__navaja_probe__": true}`, and expects `core.invalid_input` or `core.cancelled`. With `deny_unknown_fields`, `typed()` refuses the probe first, so checks that return `<id>.*` codes may come before `ctx.check()`, as in uuid.
  - **View inputs:** through the registry, it sends every applicable option at its default, plus `input: ""` for a `Transform`. The defaults may not fail with `core.invalid_input`, `core.invalid_output` or `core.panicked`, and a `Generator` without capabilities must succeed with them.
  - **Option values:** then, one at a time, each choice, both toggle values and both integer bounds. None may fail with `core.invalid_input`, `core.invalid_output` or `core.panicked`.
- **No secrets in logs.** Tools don't log. The shell logs only the tool id, action, duration and error code.
- **Dependencies** go in [`tools/Cargo.toml`](../tools/Cargo.toml), never in the root `Cargo.toml`: `tool-gate` rejects any change to it.
  - **Already there:** `data-encoding`, `form_urlencoded`, `jiff`, `md-5`, `navaja-core`, `percent-encoding`, `serde`, `serde_json`, `sha1`, `sha2` and `uuid`, and `proptest` under `[dev-dependencies]`.
  - **In the root `[workspace.dependencies]`:** write `<crate> = { workspace = true }`. Available and not yet used by a tool: `roxmltree`, `serde_path_to_error`, `ts-rs`. The `tauri` entries are for the app only.
  - **`Cargo.lock`:** any change to `tools/Cargo.toml` changes it too. Commit the lockfile with the tool (§5).
  - **Anything else:** write its version in `tools/Cargo.toml`, as Base64's `data-encoding = "2.11.1"` does; cargo-deny rejects `*`. Moving it into the workspace table is a separate `host-change` PR.
  - **A new crate in a system-tool PR:** `crates/navaja-<x>/` is a workspace member already (`crates/*`). Write `navaja-<x> = { path = "../crates/navaja-<x>" }` in `tools/Cargo.toml`, with no version: `deny.toml` sets `allow-wildcard-paths`. The crate's own dependencies go in its own `Cargo.toml` under the same rule, `workspace = true` or a version. Of Navaja's crates, it may use only `navaja-core` ([architecture](architecture.md) §2).
  - **Allowed:** small, maintained crates with a licence on the `deny.toml` allowlist.
  - **Not allowed:** Tauri, tokio, HTTP clients and socket crates. `cargo xtask check` and cargo-deny reject them.

## 5. Test it

```sh
cargo fmt --all --check
rustfmt --edition 2024 --check tools/<id>/mod.rs   # cargo fmt skips tool modules
cargo test -p navaja-tools            # your tests + the registry checks
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask check                     # dependency rules
cargo deny --all-features check bans licenses sources   # if you added a dependency
pnpm check && pnpm lint && pnpm test  # custom views only: svelte-check, the import allowlist, Prettier, Vitest
```

`cargo fmt` never sees your tool's files: `tools/lib.rs` declares them inside `register_tools!`, and rustfmt does not expand macros. Running rustfmt on `mod.rs` also checks the files it declares, such as `tests.rs`; without `--check`, it formats them. CI runs the same check on every tool folder.

- **If you changed `tools/Cargo.toml`,** a dev-dependency included: build once, so that Cargo updates `Cargo.lock`, commit the lockfile with the tool, and run the cargo-deny line above. CI catches a lockfile left behind: its checks job runs cargo-deny and `cargo xtask check` with `--locked`, so a stale `Cargo.lock` fails there instead of being rewritten. `tool-gate` sees committed changes only. On your machine, `cargo xtask` runs with `--locked` too, and fails the same way until a build updates the lockfile.
- **On Windows, keep the checkout path short,** such as `C:\src\Navaja`. With a long one, MSVC's linker failed with LNK1104 on a build script's path over 260 characters, even with long paths turned on in Windows.

Then commit, and check what your PR touches:

```sh
git fetch origin
cargo xtask tool-gate origin/main
```

- **Commit first.** `tool-gate` compares `<base>...HEAD`, so it sees committed changes only. Before your first commit it prints `tool-gate: no new tool in this diff` and exits 0. Look for `tool-gate: ok (text tool: <id>)`, or `tool-gate: ok (system tool: <id>)` when the PR also adds a crate or changes the bindings.
- **The base** is the branch your PR targets, fetched from the main repository; CI passes `origin/<target branch>`. In a fork, add the main repository as a remote, such as `upstream`, fetch it and pass `upstream/main`.
- **Bindings:** CI also runs `cargo xtask bindings --check`. The bindings come only from the crates listed in [`bindings.rs`](../xtask/src/bindings.rs), today `navaja-core`, `navaja-ports` and the app crate, so a text tool leaves them unchanged. A system tool's crate gets bindings once `xtask bindings` exports it, which is a `host-change` PR; after that, the tool PR commits the regenerated `app/src/bindings/**`.

In tests, call your tool through `navaja_core::run_single(TOOL, action, input)`, not `invoke`, as [`tools/uuid/tests.rs`](../tools/uuid/tests.rs) does. It runs the output and error-code checks, returns `Result<Value, ToolError>`, and panics if the metadata is invalid.

Part of [`tools/base64/tests.rs`](../tools/base64/tests.rs): its helpers, five of its tests and one property, with the imports cut to what they use. The whole file also covers every variant, wrapped input, every error position, chunk boundaries and a 50 MB input.

```rust
use std::sync::atomic::AtomicBool;

use navaja_core::{BinaryValue, Ctx, Services, Value, run_single};
use proptest::prelude::*;
use serde_json::json;

use super::TOOL;

const SETTINGS: [(&str, bool); 4] = [
    ("standard", true),
    ("standard", false),
    ("url_safe", true),
    ("url_safe", false),
];

fn encode_with(text: &str, alphabet: &str, padding: bool) -> String {
    let input = json!({ "input": text, "alphabet": alphabet, "padding": padding });
    let out = run_single(TOOL, "encode", input).unwrap();
    assert_eq!(out["bytes"], Value::Null);
    out["text"].as_str().expect("text").to_owned()
}

fn encode(text: &str) -> String {
    let out = run_single(TOOL, "encode", json!({ "input": text })).unwrap();
    out["text"].as_str().expect("text").to_owned()
}

/// A decode that succeeds: the whole output object.
fn decode(text: &str) -> Value {
    run_single(TOOL, "decode", json!({ "input": text }))
        .unwrap_or_else(|e| panic!("decode {text:?}: {e:?}"))
}

fn decode_text(text: &str) -> String {
    let out = decode(text);
    assert_eq!(out["bytes"], Value::Null, "{text:?}");
    out["text"].as_str().expect("text").to_owned()
}

/// A decode that fails: `(code, details)`.
fn decode_error(text: &str) -> (String, Value) {
    let error = run_single(TOOL, "decode", json!({ "input": text })).unwrap_err();
    (
        error.code.as_str().to_owned(),
        error.details.unwrap_or(Value::Null),
    )
}

// RFC 4648 §10, plus text that uses the two alphabet-specific characters.
#[test]
fn encodes_the_rfc_vectors_and_each_alphabet() {
    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (text, base64) in vectors {
        assert_eq!(encode(text), base64);
        assert_eq!(
            encode_with(text, "standard", false),
            base64.trim_end_matches('=')
        );
        assert_eq!(decode_text(base64), text);
    }
    // 0x3f 0x3e 0x3f: "?>?" uses index 63, and "<<???>>" uses 62 and 63.
    assert_eq!(encode("?>?"), "Pz4/");
    assert_eq!(encode_with("?>?", "url_safe", true), "Pz4_");
    assert_eq!(encode("<<???>>"), "PDw/Pz8+Pg==");
    assert_eq!(encode_with("<<???>>", "standard", false), "PDw/Pz8+Pg");
    assert_eq!(encode_with("<<???>>", "url_safe", true), "PDw_Pz8-Pg==");
    assert_eq!(encode_with("<<???>>", "url_safe", false), "PDw_Pz8-Pg");
}

#[test]
fn bytes_that_are_not_utf8_come_back_as_binary() {
    for (base64, bytes) in [
        ("/w==", &[0xff][..]),
        ("AP8", &[0x00, 0xff][..]),
        ("gICA", &[0x80, 0x80, 0x80][..]),
        ("w6g", &[0xc3, 0xa8][..]), // valid UTF-8: "è"
        ("w6", &[0xc3][..]),        // the same, cut short
        ("iVBORw0KGgo=", b"\x89PNG\r\n\x1a\n"),
    ] {
        let out = decode(base64);
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                assert_eq!(out["text"], text);
                assert_eq!(out["bytes"], Value::Null);
            }
            Err(_) => {
                assert_eq!(out["text"], Value::Null, "{base64}");
                assert_eq!(
                    out["bytes"],
                    serde_json::to_value(BinaryValue::from_bytes(bytes)).unwrap()
                );
            }
        }
    }
    assert_eq!(decode("/w==")["bytes"], json!({ "len": 1, "hex": "ff" }));
}

#[test]
fn padding_must_be_complete_or_absent() {
    for (text, column, expected, found) in [
        ("QQ=", 3, 2, 1),
        ("QQ===", 3, 2, 3),
        ("QUI==", 4, 1, 2),
        ("QUJD=", 5, 0, 1),
        ("QUJD====", 5, 0, 4),
    ] {
        let (code, details) = decode_error(text);
        assert_eq!(code, "base64.bad_padding", "{text:?}");
        assert_eq!(
            details,
            json!({ "line": 1, "column": column, "expected": expected, "found": found }),
            "{text:?}"
        );
    }
    let (_, details) = decode_error("QQ\n =");
    assert_eq!(details["line"], 2);
    assert_eq!(details["column"], 2);
}

#[test]
fn messages_never_repeat_the_input() {
    let canary = "SECRETZZ";
    for text in [
        format!("{canary}!"),
        format!("{canary}Q"),
        format!("{canary}QQ="),
        format!("{canary}é"),
        format!("{canary}\n{canary}?{canary}"),
    ] {
        let error = run_single(TOOL, "decode", json!({ "input": text })).unwrap_err();
        assert!(error.code.as_str().starts_with("base64."), "{text:?}");
        assert!(!error.message.contains(canary), "{}", error.message);
        assert!(
            !error.message.contains(['!', '?', 'é']),
            "{}",
            error.message
        );
        let details = error.details.unwrap().to_string();
        assert!(!details.contains(canary), "{details}");
    }
}

#[test]
fn cancelled_before_any_work() {
    let cancel = AtomicBool::new(true);
    let services = Services::new();
    let ctx = Ctx::new(&cancel, &|_| {}, &services, &[]);
    let error = super::encode(b"foo", super::Alphabet::Standard, true, &ctx).unwrap_err();
    assert_eq!(error.code.as_str(), "core.cancelled");
    for text in ["Zm9v", "Zm9v\n"] {
        let error = super::decode(text, &ctx).unwrap_err();
        assert_eq!(error.code.as_str(), "core.cancelled");
    }
}

// ---- Proptest round trips, 10,000 cases each (roadmap M3 exit) ----

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 10_000,
        // Don't write proptest-regressions/ into the tool folder (tool-gate).
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    /// decode(encode(x)) == x for every alphabet and padding setting: each
    /// case runs all four, so each setting gets 10,000 cases.
    #[test]
    fn decode_reverses_encode(text in any::<String>()) {
        for (alphabet, padding) in SETTINGS {
            let encoded = encode_with(&text, alphabet, padding);
            prop_assert_eq!(decode_text(&encoded), text.clone(), "{} {}", alphabet, padding);
        }
    }
}
```

Test the behaviour, not the plumbing:
- each mode on typical and edge input (empty, huge, non-ASCII, malformed);
- every error code;
- the property that matters, such as round trips (`decode(encode(x)) == x`) with proptest, already under `[dev-dependencies]` in `tools/Cargo.toml`. Set `failure_persistence: None`, as Base64's `config()` does, so a failing case doesn't write a `proptest-regressions/` folder into the tool folder.

To try the tool in the app, run `pnpm dev` from the repository root. Quit any other Navaja first, an installed one included. Navaja runs as a single instance, so a dev or debug build that finds another one running hands its arguments to it and exits with code 0, and you see the other app's window. End-to-end builds use their own identifier, so they are not affected.

## 6. What a tool PR may touch

| Change | May touch | Never touches |
|---|---|---|
| **Text tool** | `tools/<id>/**`, one line in `tools/lib.rs`, `tools/Cargo.toml`, `Cargo.lock` | anything else |
| **System tool** | The text-tool set, plus target-specific dependencies, an optional new `crates/navaja-<x>/`, generated `app/src/bindings/**` (once `xtask bindings` exports the tool's crate, a `host-change` PR), and `tools/<id>/ui/**` | `app/src/{shell,generic,lib}`, `app/src-tauri`, `navaja-core`, `xtask` |

If your tool needs something the host doesn't offer, open a separate `host-change` PR first. Examples are a new `OutputKind`, a new `Capability`, a new host service, or a new entry in the root `[workspace.dependencies]`.

Tauri commands and front-end code stay out of a tool PR.
