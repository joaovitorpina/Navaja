#!/usr/bin/env bash
# Spike S3.1 (docs/spikes.md): writes a throwaway harness into the checkout,
# so that .github/workflows/spikes.yml can time run_tool at 20 MB and
# CodeMirror's keystrokes at the editor's thresholds. It never commits
# anything.
#
# Usage, from anywhere in the repository:
#   bash scripts/spikes/s3-1-probe.sh create   # the tool, its view, the timing module, CodeMirror, the spec
#   bash scripts/spikes/s3-1-probe.sh remove   # removes all of it and puts app/package.json and the lockfile back
#
# What `create` writes:
# - tools/probe/: a system tool with a custom view and two actions. `sink`
#   takes { text } and returns { bytes }, the text's UTF-8 length. `source`
#   takes { bytes } and returns { text } of that many bytes. Both texts repeat
#   tools/probe/chunk.txt, a pretty-printed JSON record of about 1 KiB with
#   quotes, backslashes, newlines and 2- and 3-byte UTF-8 characters.
# - `probe,` in register_tools! (tools/lib.rs), in sorted order.
# - tools/probe/ui/View.svelte: the editor's host element, and
#   window.__s31, which the spec calls.
# - app/src/lib/s3-1.ts: the timings, in the page, with performance.now().
#   It sits in app/ because CodeMirror is installed there.
# - codemirror and @codemirror/lang-json in app/, at exact versions.
# - app/e2e/spikes/s3-1.e2e.ts. `pnpm e2e` runs only the specs
#   app/e2e/wdio.conf.ts lists, never app/e2e/spikes/, so it runs only when
#   named with --spec (scripts/spikes/s3-1-check.sh run).
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

LIB=tools/lib.rs
LINE='    probe,'
PROBE=tools/probe
TIMING=app/src/lib/s3-1.ts
SPEC_DIR=app/e2e/spikes
SPEC="$SPEC_DIR/s3-1.e2e.ts"
# Exact versions, so every OS measures the same editor.
CODEMIRROR=(codemirror@6.0.2 @codemirror/lang-json@6.0.2)

fail() {
  echo "::error::s3-1-probe: $*"
  exit 1
}

# Adds the probe's line to register_tools! and sorts the list byte by byte,
# as registry_test.rs expects.
register() {
  grep -qxF "$LINE" "$LIB" && return 0
  local start end
  start=$(grep -n '^register_tools! {$' "$LIB" | cut -d: -f1 || true)
  [ -n "$start" ] || fail "no 'register_tools! {' line in $LIB"
  end=$(awk -v start="$start" 'NR > start && $0 == "}" { print NR; exit }' "$LIB")
  [ -n "$end" ] || fail "register_tools! in $LIB has no closing brace"
  {
    head -n "$start" "$LIB"
    { sed -n "$((start + 1)),$((end - 1))p" "$LIB"; printf '%s\n' "$LINE"; } | LC_ALL=C sort
    tail -n "+$end" "$LIB"
  } > "$LIB.s3-1"
  mv "$LIB.s3-1" "$LIB"
}

unregister() {
  grep -qxF "$LINE" "$LIB" || return 0
  grep -vxF "$LINE" "$LIB" > "$LIB.s3-1" || true
  mv "$LIB.s3-1" "$LIB"
}

create() {
  [ -e "$PROBE" ] && fail "$PROBE already exists (another spike's probe?)"
  mkdir -p "$PROBE/ui/i18n" "$SPEC_DIR"

  # The text both directions carry, repeated. Inside JSON strings it holds
  # escaped quotes, backslashes and tabs; outside them, newlines and
  # indentation; and é, ñ, ü (2 bytes) and 日本語, → (3 bytes).
  cat > "$PROBE/chunk.txt" <<'EOF'
{
  "id": 4242,
  "name": "Navaja spike S3.1 record",
  "note": "Quotes \"inside\" a string, a back\\slash, a tab\there and a path C:\\Users\\navaja\\file.txt",
  "tags": ["café", "señal", "über", "日本語", "→ arrow"],
  "enabled": true,
  "ratio": 0.4242,
  "owner": { "login": "navaja-bot", "url": "https://example.invalid/users/navaja-bot", "since": "2026-12-02T20:16:08Z" },
  "items": [
    { "sku": "A-0001", "qty": 3, "price": 12.5, "label": "Ação rápida" },
    { "sku": "B-0002", "qty": 1, "price": 99.99, "label": "Größe XL" },
    { "sku": "C-0003", "qty": 7, "price": 0.25, "label": "Plain ASCII label" }
  ],
  "matrix": [[1, 2, 3], [4, 5, 6], [7, 8, 9]],
  "description": "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris.",
  "nothing": null
},
EOF

  cat > "$PROBE/mod.rs" <<'EOF'
//! Probe: spike S3.1's throwaway tool (docs/spikes.md). It moves large text
//! across run_tool in each direction. scripts/spikes/s3-1-probe.sh writes
//! this folder and removes it again; it is never committed.

use navaja_core::{
    ActionMeta, Category, Ctx, SPEC_VERSION, Tool, ToolError, ToolId, ToolMeta, UiSpec, Value,
    typed,
};
use serde::Deserialize;
use serde_json::json;

pub(crate) const TOOL: Probe = Probe;

pub(crate) struct Probe;

/// The text both directions repeat.
pub(crate) const CHUNK: &str = include_str!("chunk.txt");

/// The largest `source` output: the host's input limit.
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SinkInput {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceInput {
    bytes: usize,
}

/// `CHUNK` repeated to exactly `bytes` bytes, cut back to a char boundary.
pub(crate) fn text_of(bytes: usize) -> String {
    let mut text = String::with_capacity(bytes + CHUNK.len());
    while text.len() < bytes {
        text.push_str(CHUNK);
    }
    let mut end = bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

impl Tool for Probe {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("probe"),
            name: "Probe".into(),
            description: "Spike S3.1's throwaway timing view.".into(),
            category: Category::SYSTEM,
            keywords: vec!["spike".into()],
            icon: include_str!("icon.svg").into(),
            capabilities: vec![],
            actions: vec![
                ActionMeta::new("sink", "Sink"),
                ActionMeta::new("source", "Source"),
            ],
            tray: false,
            ui: UiSpec::Custom {
                view: "probe".into(),
            },
        }
    }

    fn invoke(&self, action: &str, input: Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
        ctx.check()?;
        match action {
            "sink" => {
                let SinkInput { text } = typed(input)?;
                Ok(json!({ "bytes": text.len() }))
            }
            "source" => {
                let SourceInput { bytes } = typed(input)?;
                if bytes > MAX_BYTES {
                    return Err(ToolError::invalid_input("Too many bytes."));
                }
                Ok(json!({ "text": text_of(bytes) }))
            }
            _ => Err(ToolError::invalid_input("No such action.")),
        }
    }
}

#[cfg(test)]
mod tests;
EOF

  cat > "$PROBE/tests.rs" <<'EOF'
use navaja_core::run_single;
use serde_json::json;

use super::{TOOL, text_of};

#[test]
fn source_returns_exactly_the_bytes_asked_for() {
    for bytes in [0, 1, 1000, 1024 * 1024 + 7] {
        assert!(text_of(bytes).len() <= bytes);
        assert!(text_of(bytes).len() + 3 >= bytes);
    }
    let out = run_single(TOOL, "source", json!({ "bytes": 5000 })).unwrap();
    assert_eq!(out["text"].as_str().unwrap(), text_of(5000));
}

#[test]
fn sink_counts_utf8_bytes() {
    let out = run_single(TOOL, "sink", json!({ "text": "é日" })).unwrap();
    assert_eq!(out, json!({ "bytes": 5 }));
}
EOF

  cat > "$PROBE/icon.svg" <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
  <path d="M4 12h16M14 6l6 6-6 6"/>
</svg>
EOF

  cat > "$PROBE/ui/i18n/en.ts" <<'EOF'
// The view's English strings (docs/adding-a-tool.md, "Writing a custom view").
export default {
  'tool.probe.status': 'S3.1 timing view',
} satisfies Record<string, string>;
EOF

  cat > "$PROBE/ui/View.svelte" <<'EOF'
<script lang="ts">
  // Spike S3.1's throwaway view (scripts/spikes/s3-1-probe.sh): it holds the
  // editor's host element and puts the timing functions on window.__s31 for
  // the end-to-end spec. It imports $lib/s3-1, which the allowlist forbids;
  // the spike never runs pnpm lint.
  import { onDestroy, onMount } from 'svelte';
  import { install, uninstall } from '$lib/s3-1';
  import chunk from '../chunk.txt?raw';

  let host = $state<HTMLDivElement | undefined>();
  let ready = $state(false);

  onMount(() => {
    if (host) install(host, chunk);
    ready = true;
  });
  onDestroy(uninstall);
</script>

<section class="flex flex-col gap-2">
  <p data-testid="s31-status">{ready ? 'S3.1 ready' : 'S3.1 loading'}</p>
  <div data-testid="s31-editor" bind:this={host} class="h-[480px] overflow-hidden border"></div>
</section>
EOF

  cat > "$TIMING" <<'EOF'
// Spike S3.1's timings (docs/spikes.md), run in the page. Written by
// scripts/spikes/s3-1-probe.sh and never committed. The spec calls them
// through window.__s31.
import { json } from '@codemirror/lang-json';
import { Channel, invoke } from '@tauri-apps/api/core';
import { basicSetup, EditorView } from 'codemirror';
import { decodeEnvelope } from './ipc';

const MIB = 1024 * 1024;
const encoder = new TextEncoder();

let chunk = '';
let host: HTMLElement | null = null;
let view: EditorView | null = null;
const texts = new Map<number, string>();

/** `chunk` repeated to `bytes` bytes of UTF-8, cut back to a whole character: the same text as the tool's text_of. */
function textOf(bytes: number): string {
  const cached = texts.get(bytes);
  if (cached !== undefined) return cached;
  const chunkBytes = encoder.encode(chunk).length;
  const whole = Math.floor(bytes / chunkBytes);
  let text = chunk.repeat(whole);
  let left = bytes - whole * chunkBytes;
  let rest = '';
  for (const char of chunk) {
    const size = encoder.encode(char).length;
    if (size > left) break;
    rest += char;
    left -= size;
  }
  text += rest;
  texts.clear();
  texts.set(bytes, text);
  return text;
}

const frame = () => new Promise<number>((resolve) => requestAnimationFrame(() => resolve(performance.now())));
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function stats(samples: number[]) {
  const sorted = [...samples].sort((a, b) => a - b);
  const at = (p: number) => sorted[Math.min(sorted.length - 1, Math.ceil(p * sorted.length) - 1)] ?? NaN;
  const round = (n: number) => Math.round(n * 10) / 10;
  return {
    n: sorted.length,
    min: round(sorted[0] ?? NaN),
    median: round(at(0.5)),
    p95: round(at(0.95)),
    max: round(sorted[sorted.length - 1] ?? NaN),
  };
}

async function runOnce(action: string, input: Record<string, unknown>) {
  const runId = crypto.randomUUID();
  const progress = new Channel();
  const started = performance.now();
  const raw = await invoke<unknown>('run_tool', { tool: 'probe', action, runId, input, progress });
  const invoked = performance.now();
  const result = decodeEnvelope(raw);
  const decoded = performance.now();
  return { total: decoded - started, decode: decoded - invoked, result };
}

/**
 * Times one direction of run_tool at `mib` MiB: `input` sends the text to
 * `sink`, `envelope` asks `source` for it. One warm-up run, then `runs`.
 */
async function ipc(direction: 'input' | 'envelope', mib: number, runs = 7) {
  const bytes = Math.round(mib * MIB);
  const text = textOf(bytes);
  const totals: number[] = [];
  const decodes: number[] = [];
  let checked = false;
  for (let i = 0; i <= runs; i++) {
    const run =
      direction === 'input'
        ? await runOnce('sink', { text })
        : await runOnce('source', { bytes });
    if (!run.result.ok) throw new Error(`${direction} ${mib} MiB: ${run.result.error.code}`);
    if (!checked) {
      // The text arrived whole: outside the timing, once per size.
      const value = run.result.value as Record<string, unknown>;
      if (direction === 'input' && value.bytes !== encoder.encode(text).length) {
        throw new Error(`sink counted ${String(value.bytes)} bytes, not ${bytes}`);
      }
      if (direction === 'envelope' && value.text !== text) {
        throw new Error(`source sent a different text at ${mib} MiB`);
      }
      checked = true;
    }
    if (i === 0) continue;
    totals.push(run.total);
    decodes.push(run.decode);
    await sleep(50);
  }
  return { direction, mib, bytes, total: stats(totals), decode: stats(decodes), samples: totals.map((t) => Math.round(t)) };
}

/**
 * Times `keys` single-character inserts at the cursor, in the middle of a
 * `mib` MiB document, with JSON language support or as plain text.
 */
async function editor(mib: number, language: 'json' | 'plain', keys = 200, gap = 50) {
  if (!host) throw new Error('no editor host');
  view?.destroy();
  view = null;
  await frame();
  const doc = textOf(Math.round(mib * MIB));
  const created = performance.now();
  // The editor fills its 480 px host and scrolls itself, as the real one will.
  const fill = EditorView.theme({ '&': { height: '100%' }, '.cm-scroller': { overflow: 'auto' } });
  view = new EditorView({
    doc,
    extensions: language === 'json' ? [basicSetup, fill, json()] : [basicSetup, fill],
    parent: host,
  });
  const firstFrame = (await frame()) - created;
  // Inside a string value near the middle, where typing keeps the JSON valid.
  const marker = '"description": "';
  const at = doc.indexOf(marker, Math.floor(doc.length / 2));
  const pos = (at < 0 ? Math.floor(doc.length / 2) : at + marker.length);
  view.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: 'center' }) });
  view.focus();
  await frame();
  // Let the background parse and the first measure settle, as before a user types.
  await sleep(1000);
  const toFrame: number[] = [];
  const toNextFrame: number[] = [];
  for (let i = 0; i < keys; i++) {
    const current = view;
    const start = performance.now();
    current.dispatch({ ...current.state.replaceSelection('a'), scrollIntoView: true, userEvent: 'input.type' });
    const first = await frame();
    const second = await frame();
    toFrame.push(first - start);
    toNextFrame.push(second - start);
    await sleep(gap);
  }
  const length = view.state.doc.length;
  const inserted = length - doc.length;
  if (inserted !== keys) throw new Error(`${inserted} characters inserted, not ${keys}`);
  return {
    mib,
    language,
    keys,
    line: view.state.doc.lineAt(view.state.selection.main.head).number,
    lines: view.state.doc.lines,
    firstFrame: Math.round(firstFrame),
    keystroke: stats(toFrame),
    keystrokePainted: stats(toNextFrame),
  };
}

function environment() {
  return {
    userAgent: navigator.userAgent,
    devicePixelRatio: window.devicePixelRatio,
    viewport: [window.innerWidth, window.innerHeight],
    hardwareConcurrency: navigator.hardwareConcurrency,
  };
}

type S31 = { ipc: typeof ipc; editor: typeof editor; environment: typeof environment };

export function install(element: HTMLElement, text: string): void {
  host = element;
  chunk = text;
  (window as Window & { __s31?: S31 }).__s31 = { ipc, editor, environment };
}

export function uninstall(): void {
  view?.destroy();
  view = null;
  host = null;
  texts.clear();
  delete (window as Window & { __s31?: S31 }).__s31;
}
EOF

  cat > "$SPEC" <<'EOF'
// Spike S3.1 (docs/spikes.md): run_tool at 20 MB and CodeMirror's keystrokes,
// timed in the page by app/src/lib/s3-1.ts. scripts/spikes/s3-1-probe.sh
// writes this file to app/e2e/spikes/, which wdio.conf.ts's spec list leaves
// out, so `pnpm e2e` skips it; `s3-1-check.sh run` runs it alone with
// --spec. It writes everything it measured to app/e2e/output/s3-1.json and
// prints it after S31RESULT.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { $, browser, expect } from '@wdio/globals';
import { screenshot } from '../support/screenshot';

const output = fileURLToPath(new URL('../output/', import.meta.url));
const results: Record<string, unknown> = { ipc: [], editor: [] };
/** Probe runs logged before this run, by an earlier run on the same machine. */
let logLinesBefore = 0;

type Page = Window & {
  __s31: {
    ipc: (direction: string, mib: number) => Promise<unknown>;
    editor: (mib: number, language: string) => Promise<unknown>;
    environment: () => unknown;
  };
};

/**
 * The app's log folder. A release build ignores NAVAJA_APP_DIR (paths.rs)
 * and logs to the OS's own Navaja folder; a debug build uses NAVAJA_APP_DIR.
 */
function logsDir(): string | undefined {
  const home = homedir();
  const candidates = [
    process.env.NAVAJA_APP_DIR && join(process.env.NAVAJA_APP_DIR, 'logs'),
    process.platform === 'win32' && process.env.APPDATA && join(process.env.APPDATA, 'Navaja', 'logs'),
    process.platform === 'darwin' && join(home, 'Library', 'Application Support', 'Navaja', 'logs'),
    process.platform === 'linux' &&
      join(process.env.XDG_CONFIG_HOME || join(home, '.config'), 'navaja', 'logs'),
  ];
  return candidates.find((dir): dir is string => typeof dir === 'string' && existsSync(dir) && readdirSync(dir).length > 0);
}

/** Rust's own duration for each probe run, from the app's log lines, in order. */
function rustTimes(): Array<{ action: string; ms: number }> {
  const dir = logsDir();
  results.logs = dir ?? null;
  if (!dir) return [];
  const lines = readdirSync(dir)
    .sort()
    .flatMap((name) => readFileSync(join(dir, name), 'utf8').split('\n'));
  const times: Array<{ action: string; ms: number }> = [];
  for (const line of lines) {
    if (!line.includes('probe')) continue;
    const action = /action[=":\s]+"?(sink|source)/.exec(line)?.[1];
    const ms = /\bms[=":\s]+(\d+)/.exec(line)?.[1];
    if (action && ms) times.push({ action, ms: Number(ms) });
  }
  return times;
}

describe('S3.1 IPC and editor', () => {
  before(async () => {
    await browser.setTimeout({ script: 900_000 });
    await browser.execute(() => {
      window.location.hash = '#/tool/probe';
    });
    await expect($('[data-testid="s31-status"]')).toHaveText('S3.1 ready');
    results.environment = await browser.execute(() => (window as unknown as Page).__s31.environment());
    logLinesBefore = rustTimes().length;
  });

  it('times run_tool in each direction', async function () {
    this.timeout(1_800_000);
    for (const mib of [1, 10, 20, 50]) {
      for (const direction of ['input', 'envelope']) {
        const result = await browser.execute(
          (direction, mib) => (window as unknown as Page).__s31.ipc(direction, mib),
          direction,
          mib,
        );
        console.log(`S31 ipc ${JSON.stringify(result)}`);
        (results.ipc as unknown[]).push(result);
      }
    }
    results.rust = rustTimes().slice(logLinesBefore);
  });

  it('times keystrokes in CodeMirror', async function () {
    this.timeout(1_800_000);
    const cases: Array<[number, string]> = [
      [1, 'json'],
      [10, 'plain'],
      [2, 'json'],
      [20, 'plain'],
    ];
    for (const [mib, language] of cases) {
      const result = await browser.execute(
        (mib, language) => (window as unknown as Page).__s31.editor(mib, language),
        mib,
        language,
      );
      console.log(`S31 editor ${JSON.stringify(result)}`);
      (results.editor as unknown[]).push(result);
      await screenshot(`s3-1-editor-${mib}mib-${language}`);
    }
  });

  after(() => {
    mkdirSync(output, { recursive: true });
    writeFileSync(join(output, 's3-1.json'), JSON.stringify(results, null, 2));
    console.log(`S31RESULT ${JSON.stringify(results)}`);
  });
});
EOF

  register
  pnpm --dir app add --save-exact "${CODEMIRROR[@]}"
  echo "Probe created."
}

remove() {
  rm -rf "$PROBE" "$SPEC" "$TIMING"
  rmdir "$SPEC_DIR" 2> /dev/null || true
  unregister
  git checkout -- app/package.json pnpm-lock.yaml
  echo "Probe removed."
}

case "${1:-}" in
  create) create ;;
  remove) remove ;;
  *)
    echo "usage: $0 create|remove" >&2
    exit 2
    ;;
esac
