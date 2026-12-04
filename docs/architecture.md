# Navaja architecture

This describes the v1 design accepted in [ADR 0001](adr/0001-stack.md): Tauri 2 with Svelte 5, all tool logic in Rust, and fully offline operation.

- [roadmap.md](roadmap.md) has the milestones, the spikes and how the work is verified.
- A marker such as **(S2.2)** refers to a spike there. A spike gates the work that comes after it.

## 1. Invariants

- **Rust owns** the registry, tool logic, search ranking, settings, logs, clipboard writes and the updater.
- **The webview** renders data and sends intents. It has no network, filesystem, dialog or shell permission.
- **Tools are pure and synchronous** (JSON in, JSON out). They never print, prompt, start a runtime, open a connection or receive a file path. In v1, text tools take pasted text; file input and output come after v1.
- **Generic commands** serve every tool. `UiSpec` renders every text tool. Navigation, search and tray entries all come from `list_tools()`.
- **OS-specific code sits behind traits**, one module per OS, or per OS family where Linux and macOS share the code: `navaja_ports::Platform` and the app's `ShellPlatform`.

## 2. Repository layout

```
Navaja/
├── README.md · CONTRIBUTING.md (setup, checks, PR rules; links manual-qa.md) · SECURITY.md · LICENSE
├── Cargo.toml            virtual workspace: crates/*, tools, app/src-tauri, xtask · [workspace.lints]
├── rust-toolchain.toml · clippy.toml · deny.toml · js-licenses.toml · release-plz.toml · renovate.json · .gitattributes (eol=lf)
├── .config/nextest.toml  test groups for tests that share machine state (the clipboard)
├── package.json · pnpm-workspace.yaml   (pnpm 12 pinned via packageManager; workspace root lets Vite serve ../tools)
├── eslint.config.mjs · prettier.config.mjs · .prettierignore   (load app/'s configs from the root, so they also cover tools/*/ui)
├── .github/workflows/    ci · advisories · bundle · spikes · release · release-build
├── crates/
│   ├── navaja-core/      Tool, ToolMeta, UiSpec, payload types, ToolError, Ctx, Registry, search::rank, sys::spawn_system
│   ├── navaja-ports/     model · platform · gather · explain · render · kill · sys/{windows,linux,macos}/ · testing (FakePlatform) · tests/{golden,fixtures,snapshots,live.rs}
│   └── navaja-docker/    ContainerEngine over bollard 0.21 ("pipe" feature only) + local-only endpoint validator
├── tools/                crate navaja-tools, one folder per tool
│   ├── lib.rs            register_tools! { … }   ← the one registration line per tool
│   ├── registry_test.rs  folders == list, ids == folders, spec/view/i18n consistency, side-effect-free action probe
│   ├── base64/ hash/ json/ jwt/ url/ uuid/       mod.rs · icon.svg · tests.rs · snapshots/
│   └── ports/            mod.rs · icon.svg · ui/View.svelte (+PortTable, WhyPanel, KillDialog) · ui/i18n/en.ts
├── app/                  the only pnpm package (Vite root + Tauri project)
│   ├── src/bindings/     ts-rs output; never hand-edited; CI drift check
│   ├── src/lib/          ipc · links · router · i18n · theme · copy · CopyButton · ToolIcon · view-kit/ (the only API custom views may import) · components/ui/ (shadcn copies)
│   ├── src/shell/        Shell · Sidebar · CommandPalette · ToolHost · Home · SettingsView · AboutView · OpenLogsButton · dialogs
│   ├── src/generic/      GeneratorView · TransformView · OptionControl · OutputView (one renderer per OutputKind)
│   ├── src/editor/       CodeMirror 6 {@attach} + size thresholds
│   ├── e2e/              wdio.conf.ts · strace-guard.sh (Linux) · data-folder-check.mjs · support/{app,screenshot}.ts · specs/{launch,smoke,single-instance,egress,uuid,json,ports}.e2e.ts · last/data-folder.e2e.ts
│   ├── eslint/           config.js (ESLint) · view-imports.js (the custom-view import allowlist, §4) · view-files.js (what tools/ may hold, §4) · their tests
│   └── src-tauri/        crate navaja · features: default [docker], updater (M6), e2e
│       ├── tauri.conf.json · tauri.release.conf.json (updater artifacts + pubkey) · e2e.conf.json
│       ├── capabilities/main.json · acl.lock.json · nsis/hooks.nsh
│       ├── src/          commands · state · paths · window · guard · tray · opener · hotkey · args · clipboard · settings · channel · updater · logging · crash · platform/{mod,unix,linux,macos,windows}.rs
│       └── tests/        privacy.rs (canary input kept out of logs and crash files) · clipboard/ (the clipboard privacy markers, one module per OS)
├── xtask/                check · acl · tool-gate · bindings · licenses · icons · notices · capture-ports · measure · verify-release · manifests
├── assets/brand/         navaja.svg · tray-template.svg · tray-color.svg · GUIDELINES.md
├── packaging/            winget / scoop / homebrew templates · dryrun.json (scratch repo only)
├── scripts/              check-eol.sh · check-identifiers.sh · check-fixture-secrets.sh (CI) · cloud-setup.sh · cloud-e2e.sh · cloud-node.sh (Linux cloud sessions) · advisories/ (advisories.yml) · spikes/ (spikes.yml)
└── docs/                 adr/ · architecture.md · roadmap.md · spikes.md · manual-qa.md · adding-a-tool.md · install.md · privacy.md · wayland-shortcut.md · release.md
```

### Dependency rules

```
navaja (app) ─► navaja-tools ─► navaja-ports ─► navaja-core
   ├─► navaja-core      └──────────────────────► navaja-core
   └─► navaja-docker [feature "docker"] ─► navaja-ports
```

- Crates under `crates/*` depend only on `navaja-core`. The one exception is `navaja-docker`, which also depends on `navaja-ports` for the `ContainerEngine` trait and the model types.
- Tools may use any `crates/navaja-*` crate except `navaja-docker`.
- Nothing depends on `tools/` or on the app.
- **No networking outside `navaja-docker` and the app.** Only their dependency trees may contain Tauri, tokio, mio, socket2, an HTTP client or bollard. The one other exception is xtask, a repository tool that never ships: it resolves the app's ACL with tauri-utils (§5). `cargo xtask check` asserts this over the normal dependencies of every other workspace crate, at any depth, and names the path to each one it finds. cargo-deny `wrappers` back it up for reqwest, hyper and bollard, and they cover xtask too.
- **Two network dependencies, each with one owner.** Only `navaja-docker` pulls in bollard and hyper, and only `tauri-plugin-updater` pulls in reqwest.
  - **Test builds only:** hyper also comes in through axum, the WebDriver server inside `tauri-plugin-wdio-webdriver`. That plugin is part of the app's test-only `e2e` feature (§5), never of a release build, and cargo-deny allows axum under it alone.
- **Lints** ban printing, `exit`, `unsafe` outside FFI modules, socket and resolver calls, and `Command::new`.
  - **One exception:** the bind-only reserved-range probe in navaja-ports' Windows module (M5). It never calls `listen()` or `connect()`, and it is allowlisted in its FFI module.
  - **Process start:** processes start only through `navaja_core::sys::spawn_system`, which takes an absolute OS program path, sets `CREATE_NO_WINDOW` and applies a timeout. The one exception is tauri-plugin-opener, which hands a page to the browser or a folder to the file manager for `open_url` and `open_logs` (§5). `clippy.toml` bans its functions (`open_url`, `open_path`, `reveal_item_in_dir`, `reveal_items_in_dir` and `OpenerExt::opener`) everywhere but the app's `opener.rs`.

## 3. Core interfaces (`navaja-core`) and the registry

```rust
pub trait Tool: Send + Sync + 'static {
    fn meta(&self) -> ToolMeta;                                        // called once, cached
    fn invoke(&self, action: &str, input: Value, ctx: &Ctx) -> Result<Value, ToolError>;
    fn detect(&self, _sample: &str) -> Option<u8> { None }            // reserved for smart detection/extensions
}
pub struct ToolMeta {
    pub spec_version: u16,                 // 1
    pub id: ToolId,                        // [a-z][a-z0-9_]*, == folder; "<publisher>__<name>" reserved for extensions
    pub name: String, pub description: String,   // English fallbacks for i18n
    pub category: Category,                // open id newtype: ENCODERS, FORMATTERS, GENERATORS, SYSTEM;
                                           // label and position are host-side (CategoryInfo)
    pub keywords: Vec<String>, pub icon: String, // allowlisted SVG, rendered via CSS mask (never {@html})
    pub capabilities: Vec<Capability>,     // open: "process.inspect", "process.kill", "container.engine"
    pub actions: Vec<ActionMeta>,          // { id, label, destructive }
    pub tray: bool,                        // appears in the tray menu (no tray.rs change per tool)
    pub ui: UiSpec,
}
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiSpec { Transform(TransformSpec), Generator(GeneratorSpec), Custom { view: String }, #[serde(other)] Unsupported }
pub enum OutputKind { Text, Code { lang: String }, KeyValue, Diagnostics, Binary, #[serde(other)] Unsupported }
pub struct ToolError { pub code: ErrorCode, pub message: String, pub details: Option<Value> }
// codes: core.{unknown_tool, unknown_action, invalid_input, invalid_output, cancelled, panicked} | <id>.<snake>; messages never echo input
pub struct Ctx<'a> { /* cancel flag, throttled progress callback, capability-gated services */ }
```

```rust
// tools/lib.rs — one sorted line per tool; registry_test.rs fails if a folder is missing from the list
register_tools! {
    base64,
    hash,
    json,
    jwt,
    ports,
    url,
    uuid,
}
```

- **`Registry::new`** validates ids, spec references, categories and icons. It reports every problem of every tool, not just the first. The id `core` is reserved for host error codes.
  - A `Generator` action may not be `destructive`: the generator view runs on one click, with no confirmation step.
- **`Registry::categories()`** returns the categories in use, as `CategoryInfo { id, label, order }`. The labels and positions come from the host's built-in table; unknown ids sort last, by id.
- **`Registry::run`** answers an undeclared action with `core.unknown_action` without calling `invoke`, so a tool only ever sees its declared action ids. It then checks every option that applies to the action (all of a `Generator`'s, a `Transform`'s whose `modes` is empty or holds the action): an `Integer` outside `min..=max` or a `Text` longer than `limit` characters is refused with `core.invalid_input` before `invoke`, naming the option by its label, with `{ key, min, max }` or `{ key, limit }` in `details` and never the value. Tools rely on these bounds and check only what the spec can't say (adding-a-tool §4). It wraps `invoke` in `catch_unwind` and returns `core.panicked` when a tool panics.
  - **Panic hook:** the panic payload is never returned. The app must also replace the default panic hook before anything else can panic (first thing in `navaja_lib::run`, see §8): the default hook prints the payload, which may contain input, to stderr.
  - **Debug checks:** with debug assertions (the default for `cargo test`), each output must round-trip exactly through its payload type. A tool may return only its own `<id>.*` codes plus `core.invalid_input`, `core.cancelled` and `core.panicked`.
  - **Panic strategy:** a `compile_error!` stops the build if anyone switches it to `abort`.
  - **Tests:** tool tests use `navaja_core::run_single`, which runs through the same checks.
- **`search::rank`** orders matches by prefix, then word start, then substring, then subsequence.
- **Payload types** (`KeyValueRow`, `Diagnostic`, `BinaryValue`) derive ts-rs. `TS_RS_LARGE_INT=number` is set so that `u64` does not become `bigint`.

**`registry_test.rs` checks that:**
- the tool folders equal the sorted list;
- each id equals its folder name;
- `ui/View.svelte` and `ui/i18n/` exist exactly for `Custom { view: id }`;
- error codes match `<id>.<snake>`;
- every declared action, passed to `invoke` with a pre-cancelled `Ctx` and the junk input `{"__navaja_probe__": true}`, returns `core.invalid_input` or `core.cancelled` (tools parse with `typed()` and call `ctx.check()` before any side effect);
- the generic views' inputs are accepted: defaults, every choice, both toggle values and both integer bounds, none failing with `core.invalid_input`, `core.invalid_output` or `core.panicked`;
- every `ErrorCode::from_static` literal in a tool's folder is in the tool's namespace;
- `Registry::run` refuses an undeclared action with `core.unknown_action`;
- searching "uid" ranks uuid first (roadmap M2a exit).

## 4. Extensibility contract

`cargo xtask tool-gate` enforces this contract on every PR that adds `tools/<id>/`.

| Change | May touch | Never touches |
|---|---|---|
| **Text tool** | `tools/<id>/**`, **one line** in `tools/lib.rs`, `tools/Cargo.toml`, `Cargo.lock` | Anything else, including any TypeScript |
| **System tool** | The text-tool set, plus target-specific dependencies, an optional new `crates/navaja-<x>/`, generated `app/src/bindings/**` (once `xtask bindings` exports the tool's crate, a `host-change` PR), and `tools/<id>/ui/**` (custom view and i18n) | `app/src/{shell,generic,lib}`, `app/src-tauri`, `navaja-core`, `xtask` |
| **New capability, output kind or host service** | A separate, reviewed `host-change` PR | none |

- **Dependencies:** a tool PR never changes the root `Cargo.toml`; tool-gate rejects it. In `tools/Cargo.toml`, a crate already in the root `[workspace.dependencies]` takes `workspace = true`, and any other crate carries its version. Adding to the root table is a `host-change` PR.
  - **A system tool's new crate:** `crates/navaja-<x>/` joins the workspace through `crates/*`. `tools/Cargo.toml` takes it as `navaja-<x> = { path = "../crates/navaja-<x>" }`, with no version (`deny.toml` sets `allow-wildcard-paths`). The crate's own `Cargo.toml` follows the same rule for its dependencies.
- **Strings:** text goes through `t(key, fallback)`. Keys derive from the tool id, action, option and error code, and Rust's English text is the fallback, so a text tool needs no `.ts` edit. A custom view adds its own `tools/<id>/ui/i18n/en.ts`. Output values a tool builds in Rust (table values and notes, the ports why text) are English data and don't go through `t()` (roadmap §2).
- **Custom views** live in `tools/<id>/ui/`. The shell finds them with `import.meta.glob('@tools/*/ui/View.svelte')`.
  - **Imports:** the ESLint rule `navaja/view-imports` (`app/eslint/view-imports.js`) applies to every script file under `tools/*/ui/`. A view may import only:
    - relative paths that resolve inside its own `tools/<id>/ui/` folder, written without back slashes or percent escapes;
    - `svelte` and its browser subpaths, such as `svelte/store`, `svelte/transition` and `svelte/elements`. Not `svelte/internal` or anything under it, and not `svelte/compiler`, `svelte/server` or `svelte/renderer` (Svelte's custom-renderer API, for non-DOM targets);
      - the rule lists these subpaths, and a test fails when a Svelte update adds one, so each new one gets a decision;
    - `$lib/view-kit`, exactly;
    - `$bindings/<name>` and `$bindings/<dir>/<name>`, with no `.` or `..` segments.
  - **Tests:** a view's `*.test.ts` and `*.spec.ts` files may also import `vitest`, `@testing-library/svelte`, `@tauri-apps/api/mocks` and `$lib/view-kit/testing`, and nothing else.
    - `$lib/view-kit/testing` holds the shell's test helpers: `expectNoAxeViolations()` runs axe on the rendered page and fails on any violation (§6, Tests). It is refused in a view's other files, so it never reaches a build, and a view's test needs no `axe-core` import of its own.
    - So that the check sees each of Vitest's calls that take a module (see Forms checked), a test imports `vi` and `vitest` by name and under those names (`import { vi } from 'vitest'`): no `* as`, renaming, re-export or `import('vitest')`. It uses them only as `vi.<name>` and calls those six directly: no destructuring them, no `.call`, and no passing `vi` around.
    - The check reads the code as written. A test runs in Node, so one set on evading it could still reach another module, for example through the `vi` that `vi.resetModules()` returns, `eval` or Node's own APIs. Review covers that.
  - **Files:** a view folder holds only the scripts ESLint lints, with the extensions `.js`, `.mjs`, `.cjs`, `.jsx`, `.ts`, `.mts`, `.cts`, `.tsx` and `.svelte`, and the assets `.css`, `.svg`, `.json`, `.png` and `.webp`. Extensions are lower case, and the folder has no `node_modules` folder. Nothing under `tools/` is a symbolic link, a submodule, a `package.json` or a `tsconfig.json`, and no path differs from `tools/` or `tools/<id>/ui/` only in case.
    - Vite bundles any file a view imports, but ESLint skips other extensions (`.es6`, `.JS`, or none) and `node_modules`, and neither it nor Prettier follows links. A view could import such a file, and the file could import anything.
    - Vite reads the nearest `package.json` and `tsconfig.json` above each file. A `browser` field maps one file to another, and `jsxImportSource` makes JSX in a `.jsx` or `.tsx` file import `<source>/jsx-runtime`, so either could send an allowed import anywhere.
    - On Windows and macOS, `Tools/x` or `tools/<id>/UI/x` lands in the same folder as `tools/x` or `tools/<id>/ui/x`, where Vite bundles it, while ESLint's patterns and this check match the case.
    - `pnpm lint` first runs `app/eslint/check-view-files.js` over every file git tracks and fails on any of these. The script extensions are one list, shared with the ESLint config.
  - **Forms checked:** static, type-only and side-effect imports, `export … from`, `import()` and `require()`, TypeScript's `import x = require()` and `typeof import()`, and the first argument of `new URL(x, import.meta.url)`. Vite bundles that file as an asset or a worker and resolves a bare `x` through its aliases, so `x` must be allowed like an import, and an absolute URL is refused too. In a view's tests, also the first argument of `vi.mock`, `vi.doMock`, `vi.unmock`, `vi.doUnmock`, `vi.importActual` and `vi.importMock`, which Vitest resolves through the same aliases. A call by one of those names counts on any object, since `vi.resetModules()` and the like return `vi`. A computed specifier is an error, and `import.meta.glob` is not allowed. Neither is JSX, which the build turns into an import of `react/jsx-runtime` by default, nor a `@jsxImportSource` comment, which makes that import `<source>/jsx-runtime`.
  - **No opt-out:** a view can't switch rules off with a comment (`noInlineConfig`, plus markup `<!-- eslint-disable -->`). `pnpm lint` runs ESLint from the repository root with `--config`, so a config file placed under `tools/` is never used. CI runs `pnpm lint` in the checks job.
  - **Not checked:** CSS. ESLint reads neither `<style>` blocks nor `.css` files, so nothing checks where a view's CSS leads. Review checks it instead:
    - `@import` and `url()` must stay inside `tools/<id>/ui/`, like an import;
    - so must Tailwind's `@reference`, `@plugin` and `@config`, which work in a view because the app builds CSS with `@tailwindcss/vite`. `@plugin` and `@config` load JavaScript and run it in Node at build time, so review reads the code they load too.
  - **(S2.2)** Views outside `app/` work on all three OSes, through the tsconfig, Vitest and Tailwind settings and the root ESLint and Prettier configs that [ADR 0002](adr/0002-views-outside-app.md) records. The `app/src/tools/<id>/` fallback was not needed.
- **Tool preferences** never become shell `Settings` fields. `Settings.tools`, a TOML table per tool id, is reserved until a tool needs it.

## 5. App shell (crate `navaja`)

**Commands.** Every command is declared in `AppManifest::commands` and granted individually.
- **Threads:** commands that touch the OS or the disk (`run_tool`, `run_tool_raw`, `copy_text`, `settings_set`, `open_logs`, `open_url`) run off the main thread. The rest are cheap (in memory, or a few window calls) and run inline on the main thread.
- **Panics:** `Registry::run`'s `catch_unwind` contains a tool panic, and `copy_text` wraps its clipboard call in its own.

| Command | Notes |
|---|---|
| `list_tools`, `search` | |
| `run_tool(tool, action, runId, input, progress)` | Runs under `spawn_blocking` and returns an `ipc::Response` envelope; progress travels over `ipc::Channel` |
| `run_tool_raw(body)` | `run_tool` for an input with a text over 1 MiB: the request body is raw bytes (Raw IPC, below). Same checks, run path, log line, cancellation and answer |
| `cancel_run`, `copy_text` | |
| `settings_get`, `settings_set` | |
| `app_info` | |
| `shell_ready(labels)` | Shows the window once the front end has rendered (below). `labels` maps each tray item's `t()` key to its text (Tray menu, below) |
| `open_logs` | Shows `APP_DIR/logs` in the file manager, creating it (privately) if it is missing. An error if Navaja has no `APP_DIR` |
| `quit` | The tray's Quit path, so the `RunEvent::Exit` clean-up runs. Logs whether the tray or the command asked |
| `open_url(url)` | Only the URLs Navaja links to, compared exactly (below) and then handed to the browser unchanged |
| `update_check`, `update_install` | Behind the `updater` feature (M6) |

**`open_url`'s rule.** The URL must equal, byte for byte, one entry of `ALLOWED_URLS` in `opener.rs`: the URLs the front end links to. Today that is only the repository, `https://github.com/joaovitorpina/Navaja`.
- Pages under the repository are refused too. GitHub serves a fork's commits under the parent's URLs (`/raw/<sha>/…`, `/archive/<sha>.zip`), so a rule for paths would let a page open content anyone can push.
- A new link adds its exact URL to the list.
- A refusal is logged without the URL, not even its scheme.

**Hand-offs to other programs.** `open_url` and `open_logs` call tauri-plugin-opener's free functions, through `opener.rs`, the one module the lints let call them (§2). The plugin is never registered, so its own commands and its link-click script do not exist. Each hand-off runs on a short-lived thread, because opening a folder on Windows initialises COM on the calling thread.
- **Windows:** a URL goes through `ShellExecuteExW`, so a browser it starts can be Navaja's child process. A folder goes through `SHOpenFolderAndSelectItems`, which Explorer opens in its own process.
- **macOS:** `/usr/bin/open` runs briefly as Navaja's child and asks LaunchServices, so launchd, not Navaja, starts the browser or Finder.
- **Linux:** `xdg-open` (or gio, gnome-open, kde-open) starts after a double fork and `setsid`. It leaves Navaja's process tree by parentage, but a tracer that follows forks, such as `strace -f`, still follows it and the browser.
  - **Failures after the start go unseen:** tauri-plugin-opener, through the `open` crate, returns success as soon as the launcher has been executed, without waiting for it. A launcher that then fails, with no default browser set for example, shows no alert and logs nothing.
- So the offline checks (the strace guard, the S2.7 capture) must never click these links, and no end-to-end test opens a URL or the logs folder.
- **Disclosure:** `privacy.md` lists both hand-offs (roadmap M6, item 6). `SECURITY.md` does not count what the browser or file manager loads at the user's request as Navaja's traffic, even when that program is Navaja's child process.
- **A failed hand-off** logs the error's kind and the OS error code (an HRESULT in hex), never the error's text, which can quote the URL or the path.

**Raw IPC** ([ADR 0005](adr/0005-raw-ipc.md)). A top-level string of a run's input object, or of its `ok` output object, over 1 MiB of UTF-8 (`RAW_MIN_BYTES`, set once in `raw_ipc.rs` and once in `app/src/lib/ipc.ts`) crosses the IPC as raw bytes instead of JSON, in both directions. Smaller runs keep plain `run_tool` and a plain JSON answer. Both directions use one framing, a length-prefixed JSON head followed by the texts:
- **Request** (`run_tool_raw`): `[u32 LE n][n bytes of JSON head][texts]`. The head is `{ tool, action, runId, progress, input, tail }`: the run's ids, the progress channel as the page serializes it (`__CHANNEL__:<id>`), the input without the texts, and `tail`, each text's key and UTF-8 length (`[[key, bytes], …]`) in the order its bytes follow. The ids and options travel in the head, not in request headers, which must be ASCII. Tauri's postMessage fallback sends the same bytes as a JSON array of numbers, which Rust also takes.
- **Response** (`run_tool` and `run_tool_raw`): `[0x00][u32 LE n][n bytes of JSON head][texts]`, the head being `{ ok, tail }`, with `""` in place of each text in `ok`. A response with no such text stays plain JSON, which never starts with `0x00`. `decodeEnvelope` puts each text back with one `TextDecoder` call, so views get the same `RunResult` either way.
- **On Windows** a 20 MB input still takes about 0.4 s even raw (S3.1): WebView2 moves a request body at about 50 MB/s. Text over 10 MB stays out of the editor and runs only on an explicit Run (§6), so the wait comes once per run.
- **Lone surrogates:** the page encodes the texts with `TextEncoder`, which writes a lone surrogate as U+FFFD, as `editor/size.ts` counts it. Plain `run_tool` refuses one, since serde_json cannot read it.

**Input limits.** Rust checks what the webview sends:
- `run_tool` refuses malformed tool and action ids, and logs only ids the registry knows (`<unknown>` otherwise). It caps `input` at 64 MiB of string data (object keys included) and 1,000,000 JSON nodes, and returns `core.invalid_input` above that, without echoing the input. Tauri has already parsed the IPC body by then, so the cap bounds tool work, not IPC memory.
- `run_tool_raw` refuses what `run_tool` refuses, in the same order and with the same answers: a malformed run id, then malformed tool and action ids, then texts over 64 MiB in all, then the whole input over the caps above. Texts that are not valid UTF-8 are a `core.invalid_input` ("The input is not valid UTF-8."). A body it cannot read (lengths that do not add up, a malformed head, a key twice or already in the input) is refused as `malformed run_tool_raw request`. No answer echoes the input. The texts over the cap are refused before any of them is decoded, but Tauri has already received the body by then.
- Run ids are 1 to 64 ASCII letters, digits or `-`.
- `search` reads at most 200 characters of the query.
- `copy_text` refuses text over 64 MiB.
- `open_url` refuses any URL that is not on its list (`open_url`'s rule above).

Rust never runs a destructive action from argv.

**Webview hardening.** This keeps the "fully offline" promise.

- **CSP:** `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src ipc: http://ipc.localhost; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'`.
  - It also sets `dangerousDisableAssetCspModification: ["style-src"]`. Without it, Tauri's style nonces would disable the `'unsafe-inline'` that CodeMirror needs.
- **Response headers**, set in `security.headers` in `tauri.conf.json`:
  - `Permissions-Policy` denies the camera, microphone, geolocation, display capture, USB, serial, HID, Bluetooth, MIDI, payment, WebAuthn (`publickey-credentials-get`), the screen wake lock, and clipboard read and write through the async Clipboard API;
  - `X-Content-Type-Options: nosniff`.
- **DNS prefetch:** `index.html` sets `x-dns-prefetch-control: off`, so the engine makes no speculative lookups for links.
- **No external links:** the page holds no external `href`. About's repository link is a button that asks `open_url`, so a middle-click, a prefetch or a navigation has nothing to follow.
- **Capability:** it grants only the app's own commands, with no `core:default` and no plugin permission.
  - **ACL snapshot:** `app/src-tauri/acl.lock.json` holds the resolved ACL of the release configuration: `tauri.conf.json`'s capabilities with the default features, not the e2e overlay. It lists every command the ACL lets the webview call, with its windows, webviews, origins and scopes, plus denied commands and global scopes, for Linux, macOS and Windows.
  - **The one exemption:** Tauri lets `plugin:__TAURI_CHANNEL__|fetch` skip the ACL, so no capability grants it and the lock cannot list it; its `$comment` names it. `ipc::Channel` uses it for large payloads, such as `run_tool`'s progress, and it only returns data queued for the calling webview.
  - **Updating it:** `cargo xtask acl` resolves it with Tauri's own code (tauri-utils, pinned to tauri's version) from what the app's build script writes, and rewrites the file. `cargo xtask check` resolves it again and fails, naming each command that differs, until the new file is committed. So a new grant is reviewed as a diff.
  - **What it covers:** `tauri.conf.json` alone (the capabilities it names, and any inline ones), every capability file tauri-build finds under `capabilities/`, and the permission manifests of the app (from `build.rs`) and of every plugin it depends on when built with its default features (so not the `e2e` plugins). It does not cover the e2e overlay or the `TAURI_CONFIG` variable the Tauri CLI passes it in; only test builds use them.
  - **What `cargo xtask check` refuses,** because the build would read it and the snapshot would not:
    - a per-platform config beside `tauri.conf.json`: `tauri.<os>.conf.json`, `tauri.<os>.conf.json5` or `Tauri.<os>.toml`, for linux, macos, windows, android or ios. Tauri merges it over `tauri.conf.json` when it builds for that OS;
    - a `generate_context!` call with arguments, such as a config path or `capabilities = [...]`, in any file under `app/src-tauri/src`, or a renamed import of the macro.
  - **Runtime grants:** Tauri's default `dynamic-acl` feature compiles in `Manager::add_capability`, which adds a capability after start. `clippy.toml` bans it.
- **Plugins never used:** http, fs, shell, dialog, clipboard-manager and store.
- **Window:** one Rust builder creates it with:
  - incognito mode: WebView2's InPrivate mode, a non-persistent WebKit data store, an ephemeral WebKitGTK context. The data-folder canary checks on every PR that text entered into the app's text fields reaches none of the end-to-end build's data folders (roadmap §2);
  - new windows denied;
  - hidden until ready. `cargo xtask check` requires `"create": false` and `"visible": false` on every window in `tauri.conf.json`. Tauri reads a missing key as true, and would then build the window at start, without this builder, and show it before the front end is ready;
  - no devtools in release builds.
- **`navaja-guard` plugin:**
  - **Navigation allowlist:** only this OS's app origin, `tauri://localhost` on macOS and Linux and `http://tauri.localhost` on Windows. The Vite dev server is allowed only when `tauri::is_dev()` is true. A blocked navigation is logged by its scheme, never its URL.
  - **Init script** (`guard.js`), injected before any page script in each frame the engine covers. It removes `RTCPeerConnection`, `RTCDataChannel` and the other WebRTC constructors, whose ICE and STUN traffic the CSP does not govern. It also suppresses the native context menu (reload, inspect) outside text-entry fields. Inside them the native menu stays, for cut, copy and paste.
  - **One layer, not a guarantee.** The script is a layer under the CSP, and a frame it never runs in keeps the constructors.
    - WebView2 runs it in every frame, empty and `srcdoc` iframes included.
    - WebKitGTK ships with WebRTC disabled (`enable-webrtc` defaults to false, and wry leaves it).
    - On macOS, WebKit does not inject the script into `srcdoc` iframes, which the egress canary showed on its first macOS run. So macOS also turns peer connections off in the engine: `platform/macos.rs` calls `WKPreferences`' private `_setPeerConnectionEnabled:` (checked with `respondsToSelector:` first) right after the window is built, which covers every frame created afterwards. The end-to-end egress canary checks the page and four kinds of iframe on every OS.
  - **macOS text fields:** the native menu there also offers OS services: Look Up, Translate, Search With Google, Share and Services. They send the selected text only when the user picks one. `privacy.md` discloses them (roadmap M6, item 6).
- **Dead proxy:** outside dev mode, on every OS, the webview's web traffic goes to `http://127.0.0.1:9`, a closed loopback port (`DEAD_PROXY` in `window.rs`). The engine hands a proxied request's host to the proxy instead of resolving it, so nothing is resolved, and while nothing listens there, nothing leaves the machine.
  - **Who can listen there:** port 9 is privileged only on Linux, while `net.ipv4.ip_unprivileged_port_start` keeps its default of 1024. On Windows any local process can listen on `127.0.0.1:9`. On macOS any user can listen on the wildcard address, `0.0.0.0:9`, which also receives connections to `127.0.0.1:9`. Such a listener, another user's included, would receive the engine's proxied requests, host names included, and could pass them on. [ADR 0003](adr/0003-webview-network.md) discloses this; S2.7 cannot see it, since nothing listens on port 9 on the runners.
  - **Linux:** WebKitGTK looks a link's host up while it waits for the navigation decision, even when the guard then denies the navigation; the strace guard caught those lookups on the first Linux run of the navigation canary. The strace guard reports connections that stop at the proxy instead of failing on them.
  - **Windows:** wry passes it to WebView2 as `--proxy-server=http://127.0.0.1:9`, after its default arguments. Without it, S2.7 saw WebView2's network service reach Microsoft's services by itself, probe `wpad` and look up the navigation canary's host, and its component updater have BITS download what that check found.
  - **macOS:** Tauri's `macos-proxy` feature sets it on the webview's `WKWebsiteDataStore` (`proxyConfigurations`), an API of macOS 14. Without it, S2.7 saw WebKit look up the navigation canary's host.
  - **The app's own pages and IPC** never reach it: they are custom schemes on Linux and macOS, and `http://tauri.localhost` and `http://ipc.localhost` on Windows, which wry serves from the app. The end-to-end suite runs with the proxy on all three OSes.
- **macOS 14 or later:** the proxy's API sets Navaja's minimum macOS ([ADR 0003](adr/0003-webview-network.md)). `bundle.macOS.minimumSystemVersion` in `tauri.conf.json` is 14.0, and `.cargo/config.toml` sets `MACOSX_DEPLOYMENT_TARGET` to 14.0 for every cargo build, not only `tauri build`. On macOS, `ci.yml` reads the version back from what each build produced (`scripts/check-macos-target.sh`), and `bundle.yml` checks every week that the DMG's app declares 14.0 in both slices of its binary and as `LSMinimumSystemVersion` in its `Info.plist`.
- **macOS Safe Browsing:** right after the window is built, `platform/macos.rs` also turns `WKPreferences.fraudulentWebsiteWarningEnabled` off (public API, on by default), which Apple documents as the web view's warnings about suspected fraudulent content. The webview only shows Navaja's own pages, so it needs none. The aim is that WebKit stops asking the system's Safe Browsing service about pages, but S2.7 has not shown that it does: the CI VM starts the service by itself before the app, and S2.7 cannot tell a daemon that was already running from one the app woke ([ADR 0003](adr/0003-webview-network.md), section 3).
- **What Navaja cannot stop:** system services that the webview wakes outside its process tree, and that no setting reaches. S2.7 reports that traffic as disclosed instead of failing on it, and fails on anything else. [ADR 0003](adr/0003-webview-network.md) lists those services, and `privacy.md` carries ADR 0003's text for them word for word (its section 4, roadmap M6, item 6). A connection matches an entry only through the lookups its own process made before it, not through any name its address has.
- **WebView2 arguments:** Navaja passes none of its own. wry 0.57.0's `create_environment` (`src/webview2/mod.rs`) passes `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`, then `--autoplay-policy=no-user-gesture-required` while autoplay is on (wry's default, which Tauri keeps), then `--proxy-server`, but only when the app passes no arguments: arguments from the app replace all three. So an argument added later must repeat all three, each once (WebView2 uses only the last of a repeated switch), in one place in `window.rs`, and a wry upgrade must check them again against that function. S2.7 tried turning off WebView2's single sign-on with the Windows account, which did not stop `wlidsvc`'s contact with `login.live.com`, so it is not passed ([ADR 0003](adr/0003-webview-network.md)).
- **Clipboard:** `copy_text` writes through arboard on Windows and Linux and through `NSPasteboard` on macOS, and always sets the OS's exclusion markers; there is no opt-out. A native copy (Ctrl/Cmd+C, the context menu) whose selection touches a region marked `data-output` goes through it too, wherever the selection starts; copies from text fields stay native, since they hold the user's own input. What the markers achieve:
  - **Windows:** the copy stays out of clipboard history (Win+V), cloud clipboard sync and clipboard monitors.
  - **Linux** (X11 and Wayland): `x-kde-passwordManagerHint: secret` keeps it out of Klipper and other history managers that honour the hint.
  - **macOS:** the copy is written with `prepareForNewContentsWithOptions(CurrentHostOnly)`, which keeps it off Universal Clipboard on the user's own nearby devices. arboard's `set` clears the pasteboard first, which would drop that option, so macOS does not copy through it. `org.nspasteboard.ConcealedType` keeps it out of history apps that follow nspasteboard.org. No API reads the current-host-only option back, so only the Handoff check by a person (roadmap §2, manual QA) shows it works.
  - **Tested:** `copy_carries_the_privacy_markers` (`app/src-tauri/tests/clipboard`) copies through `copy_text`'s own call and reads the clipboard back through the OS's own API, not arboard. The markers must be there, and an ordinary copy must carry none of them. It does not check what history apps then do with them. A person checks Windows clipboard history (spikes.md, "M2a exit check") and Klipper on KDE Plasma 6 Wayland (roadmap §2, manual QA), in M2a and M6. Nothing checks macOS history apps yet.
    - **Windows**, on every PR (CI's windows-2025): the three formats, the two DWORDs 0, through Win32.
    - **macOS**, on every PR (CI's macos-26): the `org.nspasteboard.ConcealedType` type, through `NSPasteboard`.
    - **Linux**, over X11 only: the `x-kde-passwordManagerHint` target, holding `secret`. With `WAYLAND_DISPLAY` set, arboard copies over Wayland's data-control protocol when the compositor offers it (KDE, wlroots), and otherwise falls back to X11 through Xwayland (GNOME). The check runs the same probe as arboard. So it skips where the copy goes over Wayland, and on GNOME Wayland it checks the X11 copy that ships there. It also needs an X display. CI's nextest step has none, so on CI it prints why it skipped and passes; run it under `xvfb-run` (roadmap §2, local commands). No automated check reads the Wayland copy; the Klipper check by a person covers it.

**Plugins used:**
- Tauri core `tray-icon`;
- `single-instance`, registered first. Known issue: on macOS it hands off through a world-shared socket in `/tmp` with no peer check; the fix is roadmap M2b, item 9;
- `window-state`;
- `opener`, from Rust only and never registered (see "Hand-offs to other programs" above);
- `updater` (M6);
- `global-shortcut` (a stretch goal).

**End-to-end builds** (`--features e2e --config src-tauri/e2e.conf.json`) also load `tauri-plugin-wdio` and `tauri-plugin-wdio-webdriver`, and register one more tool, `e2e_echo` (`e2e_tools.rs`), which returns its text and lets `raw-ipc.e2e.ts` send 20 MiB each way. Their front end is built with `VITE_NAVAJA_E2E=1`, which hands that spec the page's IPC client (`window.__navajaE2E`, `app/src/main.ts`); Vite drops that code from every other build. They never reach a release. `cargo xtask check` fails if the default features reach `e2e` or either plugin, directly or through other features, if a feature other than `e2e` names a plugin, or if a plugin stops being optional. It also fails if `e2e.conf.json` overrides anything other than the identifier and the capabilities, so the tests run the shipped CSP and keep `withGlobalTauri` off. Each run is kept apart from a Navaja the developer already uses:
- **Own identifier:** `io.github.joaovitorpina.Navaja.e2e`. An installed copy or a `pnpm tauri dev` instance holds a different single-instance lock and webview profile, so it cannot take over the test launch.
- **Capability:** the overlay adds `wdio:default` and nothing else. There is still no `core:default`, so the app's own commands run under the same grants as in production.
- **WebDriver server:** it listens on 127.0.0.1:4445 (or `TAURI_WEBDRIVER_PORT`) with no authentication, so the app starts it only when a test harness launched it: `@wdio/tauri-service` sets `WDIO_EMBEDDED_SERVER`, and any other harness sets `NAVAJA_E2E_WEBDRIVER`. An e2e binary started by hand (it shares `target/debug/navaja` with ordinary debug builds) opens no port. The harness fails fast when the port already accepts connections, instead of driving whatever holds it, such as an app left over from an aborted run.
- **App directory:** the harness always points `NAVAJA_APP_DIR` at a fresh temporary directory, even when the developer has exported one, so a run never reads or writes real settings and logs.

**Lifecycle**, implemented through `ShellPlatform` from roadmap M2b, item 1:
- **Startup:** the window stays hidden until the front end calls `shell_ready`. If it has not after 5 s, Rust shows the window anyway, with whatever has rendered, and logs "front end did not report ready; showing the window anyway". The error view comes from the front end: it shows when one of its first IPC calls (`list_tools`, `settings_get`, `app_info`) fails, and the front end then reports ready. A second launch or a tray action that comes before ready waits for it: the requested tool is kept and opened once the window shows.
- **Close:** in M2a nothing handles a close request yet, so closing the window quits the app on every OS, without the `quit` log line. From M2b:
  - Windows asks once whether to go to the tray or quit.
  - macOS hides the window. Dock reopen shows it, Cmd+Q quits, and the menu gains "Settings… ⌘,".
  - Linux hides only when a StatusNotifier host is registered, using a cached zbus check with a 200 ms timeout. Otherwise closing quits.
    - **The check** (`platform/linux.rs`) reads the `org.kde.StatusNotifierWatcher` watcher's `IsStatusNotifierHostRegistered` property on the session bus. No session bus, no watcher, an error or no answer within 200 ms all mean no host. It starts at launch on a thread of its own, so its wait never delays the window, and logs its result once, as `registered` with nothing else from D-Bus, which spike S2.4 reads on each desktop.
    - **Kept for the life of the process:** the answer is never refreshed. Turning a host on after launch (GNOME's AppIndicator extension, say) takes effect at the next launch, and until then closing quits, as everywhere in M2a. Turning one off after launch can leave the window hidden with no icon, and a second launch shows it again.
- **Hide policy (S2.5):** if destroying the webview saves at least 50 MB on Windows and a cold show takes at most 500 ms at the median, the policy is hybrid. The webview stays warm for 5 minutes after hiding and is then destroyed. Otherwise it always stays warm.
- **Tray menu:**
  - Open Navaja;
  - Search tools…;
  - every tool with `meta.tray`;
  - Check for updates (M6, direct installs only);
  - Quit.
  - **Labels:** each item's text comes from the front end's `t()`, under `shell.tray.open`, `shell.tray.search` and `shell.tray.quit`, and `tool.<id>.name` for a tool (`app/src/lib/tray.ts`). The tray is built in `setup`, before the front end exists, so the menu starts with English fallbacks in `tray.rs`: the tool's `meta.name` for a tool. `shell_ready` sends the texts, and Rust sets each item's text in place without rebuilding the menu. It ignores a key no item uses, and a blank text or one over 120 characters, which leave the item as it was. The tooltip, the product name "Navaja", stays a literal, like the start-failure view's heading. The macOS app menu's "Settings… ⌘," is to take its text the same way (M2b, item 1).
- **Tray icon:**
  - Windows: a left click toggles the window, and a right click opens the menu. The click takes focus from the window before it arrives, so the toggle treats the window as focused if it had focus in the last 500 ms.
  - macOS: a template icon, tinted by the system; a click opens the menu.
  - Linux: the menu only, since click events do not arrive. When no appindicator library loads, there is no tray: a warning is logged and the app runs without it.
- **Single instance:** forwards `--toggle`, `--show` and `--tool <id>`.
  - **Linux:** before the Tauri builder runs, a second launch asks the session bus whether a running Navaja owns the plugin's name, `<identifier>.SingleInstance`. If one does, it makes the plugin's `ExecuteCallback` call itself (`platform/linux/handoff.rs`), with argv, the working directory and `--activation-token=<token>` from `XDG_ACTIVATION_TOKEN` or else `DESKTOP_STARTUP_ID`, then returns 0 from `run`. Otherwise it starts as the primary, and the plugin stays registered for it. `args::parse` keeps a token only in that `=` form, printable ASCII, not starting with `-`, and at most 512 bytes. The token is never logged: the log says only whether one came. A primary that appears between the check and the plugin's setup gets the plugin's own hand-off, without the token.
  - It is keyed on the app identifier. A dev or debug launch while another Navaja runs, an installed one included, hands its arguments to that instance and exits with code 0. End-to-end builds use their own identifier, set in `e2e.conf.json`.
  - **Wayland:** a second launch raises and focuses the window, whether it is visible but unfocused, minimized or hidden, when its launcher set an activation token. The primary shows the window, then hands the forwarded token to the compositor on the main thread (`platform/linux/focus.rs`): GTK's `set_startup_id`, which sends xdg-activation's `activate`, instead of `set_focus`, which would have GTK ask for a new token that GNOME and KDE refuse. It sets the token on the GDK window when the window is already mapped, so that GTK keeps no spent token for its next map, and on the GTK window otherwise, which activates when it maps. Only a Wayland display does this, as GDK reports it; X11, including Xwayland under `GDK_BACKEND=x11`, and a second launch without a token keep `set_focus`. xdg-shell has no request that restores a minimized window, so one comes back only if the compositor restores it when it activates it (roadmap M2b, item 8). Launchers differ in whether they set a token, and a launch from a plain terminal may carry none. Tray-menu actions still cannot take focus or restore a minimized window there, and M2b keeps that as a known limitation: the shell draws the menu, so the app never gets a token for the click.
- **Elevated or root start:** shows a "not needed" banner. On Linux and macOS, Navaja refuses to start as root unless given `--allow-root`.

## 6. Front end

- **Layout:**
  - a category sidebar sorted by category order, then name;
  - a Home grid;
  - a 30-line hash router;
  - a Ctrl/Cmd+K palette that searches through Rust's `search`.
- **State:** `$state` holds small UI state. Outputs, port rows and big strings live in `$state.raw`. No web storage is used.
- **Generic views:** `ToolHost` picks the view from the `UiSpec`. GeneratorView runs on demand. TransformView runs a live spec 150 ms after the last change to the input, the mode or an option while the input is up to 1 MB, and otherwise from Run; empty input clears the outputs instead of running. Both cancel the previous run and drop stale results. One ConfirmDialog serves every destructive action (`lib/ConfirmDialog.svelte`, in view-kit): a Bits UI alert dialog that opens with focus on Cancel, closes on Esc or Cancel without running anything, and gives focus back to the control that opened it. TransformView asks through it before a destructive mode runs, from Run only.
- **CodeMirror 6**, through a 60-line `{@attach}`:

  | Input size (UTF-8) | Editor behaviour |
  |---|---|
  | Up to 1 MB | Full language support, with diagnostics from Rust |
  | 1-10 MB | Plain text, with a Run button |
  | Over 10 MB | Kept out of the editor; a preview plus "Copy all" |

  The sizes are in MiB, as S3.1 measured them (1 MB = 2^20 bytes), and are set in one place, `app/src/editor/size.ts`. `InputEditor` picks the band and moves between them as the text changes: a paste that would pass 10 MB leaves the editor, whole. The editor's text box takes the view's label as its accessible name, and copies from it stay native (§5, Clipboard). The editor keeps the line ending text brings in, CRLF or LF, and Enter types it, so a tool gets pasted Windows text with its CRLFs (the hash tool then matches `certutil` on the file). CodeMirror stores one ending per document, so a paste that mixes them takes its first one throughout; a paste into existing lines takes the editor's. Text over 10 MB keeps its endings exactly.

  In the 1 MB band, TransformView marks a result's `Diagnostics` outputs in the input editor, through `@codemirror/lint`: a wavy underline under the character at each diagnostic's line and column (the whole line when there is no column, a point at a line's end), with its message on hover (`markersFor` in `app/src/editor/codemirror.ts`). Rust counts columns in UTF-16 code units and ends lines where CodeMirror does, so the positions match. A new result replaces the markers; an error, emptied input or text past 1 MB clears them. A result for text edited since its run leaves the earlier markers, which move with the edits, until the next one. The Diagnostics list in the output stays, and is what screen readers and keyboard users read.

  Code output (`OutputKind::Code`) uses the same bands, read-only: up to 1 MB CodeMirror with the `lang` hint's highlighting, up to 10 MB the same as plain text, and over 10 MB a preview whose "Copy all" copies the whole value (`generic/CodeOutput.svelte`). The viewer is `contenteditable="false"` and focusable, and copies its selection from CodeMirror's state through Rust, since CodeMirror draws only the lines in view (§5, Clipboard).

  **(S3.1)** kept these thresholds: at 1 MB of JSON the keystroke p95 is 41 ms or less on every OS, and at 2 MB it reaches 120 ms on macOS ([spikes.md](spikes.md) S3.1). Large text crosses the IPC as raw bytes ([ADR 0005](adr/0005-raw-ipc.md)).
- **Components:** Bits UI 2 with shadcn-svelte copies, Tailwind v4 tokens and system fonts.
- **Accessibility:** landmarks, F6 to cycle panes, Esc, a live region, and real tables with `aria-sort`. F6 moves focus to the next pane and Shift+F6 to the previous one, wrapping around, as in browsers, VS Code, GNOME and Windows apps (`app/src/shell/panes.ts`). The panes are the elements marked `data-pane`, in page order: the sidebar, the main area, and inside it a Transform tool's input and output (a Generator's output too). Focus goes back to where it last was in that pane, or else to its first tab stop, or else to the pane itself, which shows the focus ring. The key is caught before CodeMirror sees it, so it leaves the editor, and it does nothing while a dialog is open.
- **Lint:** `pnpm lint` checks which files `tools/` holds (§4), then runs ESLint (the recommended JavaScript, TypeScript and Svelte rules, plus the custom-view allowlist from §4) and Prettier over `app/` and `tools/*/ui/`. `pnpm format` applies Prettier.
- **Tests:** Vitest with `mockIPC` and axe, and WebdriverIO end-to-end tests on all three OSes **(S2.6)**.
  - axe runs in Vitest through `expectNoAxeViolations()` (`app/src/test/axe.ts`, which views reach as `$lib/view-kit/testing`). The shell's tests run it on each page (`App.test.ts`, with `{ page: true }`, so content outside a landmark fails too), and a view's tests on the view, where landmarks are left to the shell. jsdom has no layout or computed colours, so the colour-contrast rule is off and contrast stays with a person.
  - The end-to-end tests drive the real debug app through its embedded WebDriver server (§5). On Linux they run under the strace network guard (roadmap §2).
  - Their last spec enters a canary into every text field through WebDriver, quits the app, and then runs `app/e2e/data-folder-check.mjs`, which searches the build's data folders for it (roadmap §2).

## 7. Port inspector (`navaja-ports`, `navaja-docker`, `tools/ports`)

```rust
pub enum Field<T> { Value(T), Unavailable(Reason) }                 // the UI never shows a blank
pub enum Reason { NeedsElevation, NeedsRoot, OtherUser, Protected, Exited, NotSupported, QueryFailed }
pub struct ProcId { pub pid: u32, pub started_ms: i64 }            // identity = pid + start time
pub trait Platform: Send + Sync {
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError>;   // TCP default, UDP option, v4+v6
    fn process_table(&self) -> Result<ProcessTable, PortsError>;            // pid, ppid, start, image path
    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo;             // exe, cmdline, user; cwd only for `why`
    fn findings(&self, port: u16, proto: Proto, facts: &Facts) -> Vec<Finding>;
    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError>;
}
pub trait ContainerEngine: Send + Sync { fn published(&self) -> …; fn stop(&self, id: &str) -> …; } // navaja-docker, via ctx.service
```

**Mechanisms per OS:**

| OS | Sockets to PIDs | Process details |
|---|---|---|
| Windows | `GetExtendedTcpTable` and `GetExtendedUdpTable`, with the socket's `liCreateTimestamp` | Toolhelp; the command line from `ProcessCommandLineInformation` (a PEB read where that call is missing); the working directory, for `why` only, from a PEB read (the 32-bit PEB for a WOW64 process), whose offsets live in `sys/windows/peb.rs` (spike S4.1) |
| Linux | `/proc/net` and fd inodes (procfs) | `/proc/<pid>` |
| macOS | `pcblist_n` lists every socket with its uid and last user's PID (spike S4.2); libproc finds the holders among the processes Navaja may read, and the list's PID names the rest | `sysctl KERN_PROC_PID`; libproc for the image; `KERN_PROCARGS2` for the command line; `PROC_PIDVNODEPATHINFO` for the working directory |

rustix provides signals and pidfd on Unix.

**Linux details (#77):**
- A listener that several processes hold, such as a forking server's workers, comes back once per holder.
- A socket with no holder Navaja can see keeps its uid from `/proc/net`. Its PID is `NeedsRoot` when some `/proc/<pid>/fd` was refused (spike S4.1), and `Protected` when every one was read and the socket is still listed, which means the kernel holds it.
- UDP means bound sockets that aren't connected; a connected one is a client's, on a port the kernel picked.
- The systemd unit comes from the cgroup path, as a system unit or a user unit (`systemctl --user`), for each holder and each of its ancestors. Each says whether the process heads its unit: no other process in the unit's cgroups (`cgroup.procs`, the unit's and those below it) started before it, `false` when they can't be read ([ADR 0007](adr/0007-unit-fix-when-holder-heads-it.md)). A process in a `.scope`, such as a terminal tab or a login session, has no unit.
- The command line drops trailing empty arguments: Node's `process.title`, which pm2 sets, pads `/proc/<pid>/cmdline` with NULs (spike S4.3a).
- Start times use the boot time read once per run, so a `ProcId` stays the same between snapshots even when the wall clock is adjusted.

**macOS details (#81, #82):**
- The kernel's lists (`net.inet.{tcp,udp}.pcblist_n`) give every listener and bound UDP socket with its uid, root's included, without root. libproc gives the PID only for processes Navaja may read (its own user's).
- Any other socket takes the PID the list carries, `so_last_pid`: the last process to use it, the one `lsof` and `netstat -anv` name (spike S4.2). Navaja takes it only when that process is one whose fds it was refused, so a last user that has exited, or one it could read without finding the socket, never names it; the PID is then `NeedsRoot`, as on Linux. A socket the kernel made carries PID 0 and stays `NeedsRoot` too. A record too short to hold the PID keeps its uid with PID `NotSupported`, never a guess. A socket delegated to another process (`so_e_pid`) still names the process that uses it, its holder.
- A listener shared by several processes that Navaja can't read comes back once, with the last one to use it.
- A list whose layout Navaja doesn't recognise fails the query (`QueryFailed`) rather than answering with only the sockets libproc can see.
- A socket fd matches a list entry by the kernel's socket handle when both have one, so two `SO_REUSEPORT` sockets on one port keep their own holders, and one held by several processes comes back once per holder.
- The command line (`KERN_PROCARGS2`) and working directory of another user's process need root (spike S4.1); the kernel's (PID 0) are `Protected`, a zombie's `Exited`.

**Gather and list (#83):**
- `gather()` reads one port and protocol, IPv4 and IPv6 together: the sockets, the process table, each holder's details with the working directory (`Detail::Why`), and its ancestors' without it (`Detail::Basic`), holders first, each process once. A socket that can't be attributed keeps its reason and adds no process.
- The parent chain (`gather::chain`) takes an edge only when the child started at or after the parent (Kill rule 1). It ends before a parent that started later (a stale PPID), at a parent the table doesn't list, where either start time is unavailable, and at a loop.
- `list()` is `pd ls`: one row per port, protocol and holder. A process's IPv4 and IPv6 sockets on one port are one row with each address once, IPv4 first. Sockets with no PID merge when they share the reason and the uid, and the row carries that reason in place of the PID. TCP by default, UDP only when asked. Rows sort by port, TCP before UDP, then PID, unattributed last.
- A row whose PID was reused (Windows owner verification) keeps the PID, and its name, user and start time are `Exited`, since they would describe the later process.
- `list::DEV_PORTS` flags TCP rows on the ports dev servers and debuggers use by default: 1313 (Hugo), 1420 (Tauri's Vite template), 3000 and 3001 (Next.js, Nuxt, Rails, Express), 4000 (Phoenix, Jekyll), 4173 (vite preview), 4200 (Angular), 4321 (Astro), 5000 and 5001 (Flask, ASP.NET Core), 5173 (Vite), 5500 (VS Code Live Server), 6006 (Storybook), 8000 (Django, uvicorn, `python -m http.server`), 8080 (webpack-dev-server, Spring Boot, Tomcat), 8081 (Metro), 8787 (wrangler), 8888 (Jupyter) and 9229 (Node.js inspector). Databases and other services that also run outside development are left out. A row a known system service holds isn't flagged (`list::NOT_DEV_SERVERS`): macOS's AirPlay Receiver, which `ControlCenter` runs on 5000 and 7000.

**From facts to text:**
- `gather()` collects `Facts`, and `explain()` is pure: it takes `&Facts` alone, calls no `Platform` method and reads no clock, since uptimes are measured to `Facts::now_ms`.
- `explain()` returns an `Explanation` (#84): the holder, which is the first socket holder that no other holder launched (the topmost holder, R for the kill), the port's other holders, and the suggested `Fix`. A holder has its PID, uid, name (the image's file name when the platform gave none), user, start time, uptime, working directory, masked command line, parent chain oldest first with why it ended (`ChainEnd`), and its systemd unit, its own or its nearest ancestor's. Sockets with no PID merge by reason and uid, as in the list. A reused PID's holder keeps its PID, and every other field is `Exited`.
- The fix is `Kill`, `StopPm2App` when the holder is pm2's daemon (cluster mode), which runs every pm2 app (`pm2 stop <app>`, even when the daemon heads a `pm2 startup` unit), `StopUnit` when the holder heads a systemd unit, which means no older process runs in the unit and the holder's parent doesn't either (`systemctl [--user] stop <unit>`, [ADR 0007](adr/0007-unit-fix-when-holder-heads-it.md)), `KillElevated` for a socket that can't be attributed without root or elevation, `Unavailable` with a reason for the kernel's sockets, PIDs 0, 1 and 4, and a reused PID (#87 decides what may be killed), or `Nothing` when nothing holds the port.
- `render::why_text()` returns a String. It reproduces both target outputs in `BRIEF.md` byte for byte, which the golden tests check (`crates/navaja-ports/tests/golden/`; the second output arrives in M5).
  - The brief's `pd` is a placeholder, so the command prefix is a parameter. The golden tests pass `pd`, and the app names its Kill action instead.
  - Detail lines are a two-space indent and a 14-column label: `started from`, `launched by`, `command`, then `systemd unit` and `also held by` when there are any. The chain shows its four nearest processes, a longer one starting with `... > `; the uptime shows its two largest units (`45s`, `2h 14m`, `3d 2h`). Arguments with whitespace are quoted.
  - The text is English data, like other tools' output values (#66); the ports view translates `Reason`s and its own labels through `t()`.
- A reason is shown whenever a field is unavailable (`unavailable (needs root)`), so no line has an empty value.
- Real machines are covered by insta snapshots (#85): `cargo xtask capture-ports <port>` writes one port's `Facts` on the machine it runs on to `crates/navaja-ports/tests/fixtures/captured/`, and `tests/snapshots.rs` snapshots `explain()` and `why_text()` for every file there, on every OS (fixtures from Windows, Linux and macOS are committed). Before writing, it replaces every argument after the program with `<redacted>` (`--keep-args` keeps them and adds `-keep-args` to the file name), shows the capturing account as `user` and its home as `~` (and the Windows machine name as `HOST`; `--keep-user` keeps them), and trims the process table to the holders' chains, after checking that the trimmed facts explain the same.
- Arguments that look like secrets are masked (`***`) in `explain()`, before the view or the text sees them (`explain/mask.rs`):
  - a secret name, which with `-`, `_` and `.` removed contains `password`, `passwd`, `passphrase`, `secret`, `token`, `apikey`, `accesskey`, `privatekey`, `credential` or `authorization`, or has the word `pass`, `auth` or `key`: `--name=value`, `NAME=value` and `Name: value` mask the value, and a bare `--name` masks the next argument unless it starts with `-`;
  - `Bearer` masks the next argument, and `Bearer <token>` its token;
  - `scheme://user:password@host` masks the password;
  - well-known token shapes are masked whole: JWTs, GitHub (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`), GitLab (`glpat-`), Slack (`xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-`), Stripe (`sk_live_`, `sk_test_`, `rk_live_`, `rk_test_`), `sk-` keys and AWS access key IDs.
  - MySQL's and MariaDB's clients (`mask::MYSQL_CLIENTS`, such as `mysql`, `mysqldump` and `mariadb`, by the program's file name) mask a password glued to `-p` (`-psecret` reads `-p***`); a bare `-p`, which prompts, is left alone.
  - A value glued to another program's short flag isn't masked: it can't be told apart from its other short flags.

### Kill

1. A parent-to-child edge counts only if the child started at or after the parent.
2. R is the **topmost socket holder**. `plan_kill` is the dry run: it returns R and its descendants, deepest first, plus refusals.
3. `kill` builds the plan again from a fresh snapshot. It refuses on any mismatch (`ports.plan_stale`) and signals only the confirmed set.
4. Each process's identity (PID plus start time) is re-checked just before it is signalled.
5. Unix sends SIGTERM, waits up to 3 s, then sends SIGKILL. Windows uses `TerminateProcess`.
6. A rescan reports what was killed, gone or failed, any survivors, and whether the port is now free.

**Safety rules:**
- **Ancestors are never killed by default.**
  - User-space respawners (nodemon, `node --watch`, dotnet watch, watchexec, pm2) get a separately confirmed "Stop <supervisor>".
  - systemd units and Windows services get a copyable command instead.
  - Spike S4.3a ([spikes.md](spikes.md#s43-supervisors)): the Node-based respawners (nodemon, `node --watch`, pm2) show in the chain as `node`, so the plan recognises them by their command line, not their name. Where the respawner holds the socket itself (uvicorn's reloader, pm2 in cluster mode), it is R. uvicorn's reloader is killed with its tree (#87): stopping it is what "Stop <supervisor>" would do anyway, and its worker is its descendant. pm2's daemon runs every pm2 app, not only the one on the port, so the plan refuses it (`pm2_daemon`) and the fix is `pm2 stop <app>`.
  - A holder deeper in a systemd unit (a service that runs `npm start`, a CI runner's agent, a daemon such a process left behind) gets `Kill`, with its unit still named; S4.3b decides how its restart is handled.
- **Denylist**, matched by verified identity and image path. The plan refuses each with its own `Refusal`, and the view (#91, M5) turns the redirects into their actions:

  | Target | Navaja's response | `Refusal` |
  |---|---|---|
  | PIDs 0, 1 and 4 | Refused | `system_pid` |
  | Navaja itself, its ancestors and its descendants (the webview children on Linux and Windows) | Refused | `navaja`, `navaja_ancestor` |
  | WebKit's XPC services on macOS (`com.apple.WebKit.*`), which launchd starts for Navaja's webview and other apps' | Refused | `webkit` |
  | Critical system processes: csrss, wininit, winlogon, lsass, services, smss, launchd, loginwindow, kernel_task | Refused | `critical` |
  | The compositor or display server: dwm, WindowServer, Xorg, Xwayland, gnome-shell, mutter, kwin, sway, Hyprland, weston, wayfire, labwc, river, niri, cosmic-comp, gamescope, xfwm4, cinnamon, muffin, marco | Refused | `compositor` |
  | svchost | Redirected to Stop-Service | `svchost` |
  | Docker and other container processes: docker-proxy, dockerd, containerd and its shims, `com.docker.*`, vpnkit, gvproxy, rootlessport, slirp4netns, pasta, conmon | Redirected to "Stop container" | `container` |
  | WSL processes: wslrelay, wslhost, wslservice, wsl | Explained | `wsl` |

**The plan (#87):** `kill::plan_kill(&Facts, &NavajaProcess) -> KillPlan` is pure, like `explain()`, and signals nothing.
- R is `explain()`'s holder. The plan descends from it through the process table, counting an edge only under rule 1, so a child whose PPID is stale, or whose start time can't be read, is left out and listed in `left_out` with why. The targets come deepest first, and among siblings the newest first; each has a role: `holder` (R), `heir`, `also_holds` (a descendant that holds a socket on the port too) or `descendant`.
- Names match case-insensitively with `.exe` dropped, taken from the image path where the table has one. A process with no start time, or with no name at all, is refused (`unverified`, `unidentified`) rather than guessed at; a descendant that has exited (a zombie) is skipped.
- Any refusal, for R or a descendant, refuses the whole plan and leaves `targets` empty, so a kill never stops half a tree.
- The holder of another user's socket is refused as `other_user` with `NeedsRoot` unless Navaja runs as root: Navaja compares the socket's uid with its own effective uid on Linux and macOS. That covers a macOS root listener and mDNSResponder, whose PID the kernel's list names (#85); the copy command that adds `sudo` comes with #91.
- A holder that heads a systemd unit is refused as `systemd_unit`, for the unit's command (`systemctl [--user] stop`); a holder deeper in a unit is planned, with the unit named in `unit`.
- pm2's daemon as the holder (cluster mode) is refused as `pm2_daemon`, for `pm2 stop <app>`: killing it would stop every pm2 app. It is still named in `supervisors`, with `holds`.
- A reused PID (Windows) is never a target. Its heirs, children of that PID that started after the socket was made and before the PID's current owner, become the roots, with role `heir`; with none the plan is refused as `pid_reused`. `root` is then empty, since the holder's identity is gone.
- `supervisors` names the respawners in R's chain, R included, the nearest of each kind: nodemon (`nodemon` or `nodemon.js` among its arguments), `node --watch` (a `--watch` or `--watch-path` flag before the script), dotnet watch (`dotnet-watch.dll`), watchexec, uvicorn with `--reload`, and pm2 (its `PM2 v… God Daemon` title, or `pm2/lib/Daemon.js` on Windows). `holds` says the supervisor is R itself. The plan never targets an ancestor of R; the view offers "Stop <supervisor>" as a separate confirmation.
- Socket holders on the port that R didn't launch are listed in `outside`; the plan doesn't kill them.

**The kill (#88):** `kill::kill(&Platform, &KillPlan, &NavajaProcess) -> Result<KillReport, KillDenied>` carries out a plan the user confirmed.
- It gathers the port again and plans again. Unless the new plan is the confirmed one, nothing is signalled: `KillDenied::Stale` carries the new plan to show, and the tool reports it as `ports.plan_stale` (`kill::PLAN_STALE`). The snapshot's time may differ, and so may the order of `left_out` and `outside`, which follow the OS's listing; any other difference is stale, a renamed target included (same PID and start time after an `exec`). A refused plan is `KillDenied::Refused`, and a snapshot that fails is `KillDenied::Snapshot`.
- `Platform::signal` sends one signal and re-checks the identity first. A process that exited, is a zombie, or whose PID now names a later process is `KillError::Gone` and gets nothing:
  - Linux opens a pidfd, then compares the start time in `/proc/<pid>/stat`, then signals through the pidfd (rustix), so a PID reused after the check can't be reached. A kernel without pidfds (before 5.3) gets the check, then `kill(2)`.
  - macOS compares `KERN_PROC_PID`'s start time, then calls `kill(2)`: it has no pidfd, so the window between the two calls remains.
  - Windows opens the process with `PROCESS_TERMINATE`, compares `GetProcessTimes` on that handle, and calls `TerminateProcess` (exit code 1, as `taskkill /F`) on the same handle.
- On Unix each target gets SIGTERM in the plan's order, deepest first. Once none runs, or 3 s later, each one still running gets SIGKILL. Windows sends `TerminateProcess` to each target once. Then up to 2 s more for the targets to exit, checked every 50 ms with `Platform::running` (a zombie has exited), before the rescan.
- `KillReport` comes from the rescan: `killed` (signalled and gone, with the last signal each got), `gone` (no signal sent, and no longer running), `failed` (the signal failed and the process still runs, with the error), `survivors` (signalled, SIGKILL included, and still running), `port_free` (no socket on the port; unavailable when the rescan fails) and `held_by`, the port's holders at the rescan, such as one the plan didn't reach or a server a supervisor started again.

- **Reused PIDs (Windows):** an owner PID created after the socket's timestamp counts as reused. `why` then looks for inheriting children; if there are none, the kill is refused.
- **Elevation in v1:** Navaja shows a classified reason plus a guarded copy command that checks the expected start time. A privileged helper comes after v1.

### Windows special cases (M5)

- **svchost:** mapped to service names.
- **PID 4:** a static table separates http.sys and URL ACLs, IIS, SMB on port 445 and NetBIOS on port 139.
- **No listener at all:**
  - `netsh` exclusions are parsed by digit rows only, so parsing works in any display language.
  - TCP probes bind `0.0.0.0` and `[::]` separately with `SO_EXCLUSIVEADDRUSE`.
  - The probes never call `listen()` and never touch UDP.
- **Verdict order:**
  1. socket owner;
  2. a port published by a container;
  3. wslrelay;
  4. iphlpsvc with a PortProxy rule;
  5. an exclusion plus a failed probe, meaning a reserved range;
  6. unknown.
- Fixes are explained, never performed.

### Docker (M5)

- **Endpoint order:** `DOCKER_HOST`, then the current context, then the well-known sockets.
- **Validator:** every endpoint goes through one check. It accepts `unix://` with an absolute local path, or `npipe://` with the local server `.`. Everything else is refused before any connection attempt.
- **Calls:** a 1 s timeout; list and stop only.
- **Stop container:** plan, confirm, then re-validate. It warns when the container uses AutoRemove.

## 8. Text tools, updater and distribution

| Tool | Crates | v1 behaviour |
|---|---|---|
| UUID | uuid 1.26 | v4 and v7, 1 to 10,000 at a time, four formats, upper-case option |
| JSON | Own tokenizer, with serde_json as the test oracle | Minify and validate in one pass; format counts its result in a first pass, then writes it into a buffer of exactly that size, so the peak memory is the input plus the result ([S3.2](spikes.md#s32-json-at-scale), [ADR 0006](adr/0006-json-exact-buffer.md)). Tokens are kept exactly as written. Errors give the line and UTF-16 column |
| Base64 | data-encoding | Standard or URL-safe alphabet, with or without padding. Decoding accepts any variant. Non-UTF-8 output is shown as Binary, with "Copy hex" |
| URL | percent-encoding, form_urlencoded | Component and form encode and decode |
| Hash | md-5, sha1, sha2 0.11 | MD5, SHA-1, SHA-256 and SHA-512 at once, in hex |
| JWT | data-encoding, serde_json, jiff | Strips `Bearer`. Shows exp, nbf and iat as epoch, UTC and relative time, with a status. A JWE shows its header only. Always labelled "signature not verified" |

### Updater (M6, Rust only)

- **Plugin:** `tauri-plugin-updater`, with the minisign public key and the feed URL compiled in.
- **Integrity:** `requireSignedVersion` is on and downgrades are refused. The download URL must start with `https://github.com/joaovitorpina/Navaja/releases/download/v<ver>/`.
- **No api.github.com:** `xtask verify-release` rewrites the URLs in `latest.json` so that api.github.com is never contacted.
- **Consent:** asked once on direct installs, and closing the dialog counts as No. "Check now" always works.
- **The update dialog** shows the version and a sanitised changelog, and installs only after a click.
- **Privacy text** names github.com and release-assets.githubusercontent.com, and says GitHub sees the IP address and the time of the check.

### Install channel

| Channel | How it is detected |
|---|---|
| Dev | Debug builds |
| Managed | `NAVAJA_CHANNEL` is set |
| winget | A marker beside the exe, written by NSIS `/CHANNEL=winget` (`nsis/hooks.nsh`) |
| Scoop, portable zip | A marker beside the exe |
| Homebrew | `Caskroom/navaja` |
| Direct | Everything else |

Installs from a package manager show that manager's upgrade command instead of installing in-app.

### Bundles (unsigned in v1)

- **Windows:** a per-user NSIS installer with an explicit `bundle.publisher`, plus a portable zip.
- **macOS:** a universal DMG, ad-hoc signed.
- **Linux:** deb, rpm and AppImage, built in `container: ubuntu:22.04`.
- **Updater artifacts:** produced only through `tauri.release.conf.json`.

### Operations

- **Settings:** a typed TOML file in `APP_DIR`. Writes are atomic, and a corrupt file is set aside. Unix permissions are 0700 for the directory and 0600 for files.
- **`NAVAJA_APP_DIR`:** replaces `APP_DIR` in debug builds only, so tests use a throwaway directory; the end-to-end harness always sets it to a fresh temporary one (§5). Release builds ignore it.
- **Logs:** written with tracing to `APP_DIR/logs`, rotated daily, 7 kept. They record only the tool id, action, duration and error code, never payloads. Settings and the start-failure view open the folder through `open_logs`.
- **Crash files:** `APP_DIR/crash`, 10 kept, local only. They never contain the panic payload.
- **Panic hook:** the app replaces the panic hook first thing in `navaja_lib::run`, once it knows `APP_DIR`. The hook records the location, the thread and a backtrace (symbols and source paths only), and it never reads the payload. It also never chains to the default hook, which would print the payload to stderr (journald on Linux).

## 9. Runtime extensions after v1, and why v1 does not block them

```wit
package navaja:tool@1.0.0;
interface host { is-cancelled: func() -> bool; progress: func(done: u64, total: option<u64>); }
world tool { import host; export meta: func() -> string; export invoke: func(action: string, input: string) -> result<string, string>; export detect: func(sample: string) -> option<u8>; }
```

**The plan:**
- **Adapter:** a `WasmTool` adapter implements `Tool` on the wasmtime LTS line, behind the `extensions` feature.
- **Capabilities:** each maps to a host interface granted per extension. `wasi:sockets` and `wasi:http` are never linked.
- **Sandbox:** a trapping epoch deadline and `StoreLimits` apply, nothing is preopened, and Pulley is used on notarized macOS.
- **Files:** reach extensions only as Rust-minted `FileRef` tokens.
- **Views:** declarative first. Later, a sandboxed iframe with a postMessage bridge and an injected `CommandScope` on `run_tool`; `dynamic-acl` alone is not enough.

**What makes v1 ready for this:**
- the synchronous JSON trait;
- the versioned `ToolMeta`;
- the `Unsupported` variants;
- open `Category` and `Capability` types;
- the reserved id namespace;
- `Ctx` as the host surface.
