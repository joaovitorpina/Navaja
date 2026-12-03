import { execFileSync } from 'node:child_process';
import { $, browser, expect } from '@wdio/globals';
import { goHome, selectOption } from '../support/app';
import { screenshot } from '../support/screenshot';

// The JSON tool end to end (#67): format, minify and validate in the real
// app, live in the editor's language band (S3.2's Decision, docs/spikes.md),
// a problem at its line and column, and every copy through `copy_text`. Then
// the large-paste lines of M3's exit (roadmap): a 10 MiB single-line document
// causes no main-thread task over 1 s, and a 50 MiB document formats and
// copies.
//
// Large documents are built in the page, so no 50 MiB string crosses
// WebDriver, and go in as a paste. Sizes are MiB of UTF-8, as S3.1 and S3.2
// measured them.

const MIB = 2 ** 20;

/** M3's exit: no main-thread task over this, from the paste to the result. */
const LONG_TASK_LIMIT_MS = 1_000;

/** How long a 50 MiB format and its copy may take on a CI runner. */
const LARGE_RUN_MS = 60_000;

const EDITOR = '.cm-content';
const RESULT = 'section[aria-label="Result"]';
const PROBLEMS = 'section[aria-label="Problems"]';

/** What the page keeps between calls; none of it crosses WebDriver. */
interface Page {
  /** The document the next paste puts in. */
  __jsonDoc?: string;
  /** The long-task probe's state (startProbe). */
  __probe?: { kind: 'longtask' | 'frames'; longest: number; stop: () => void };
}

async function openTool(): Promise<void> {
  await goHome();
  await browser.execute(() => {
    window.location.hash = '#/tool/json';
  });
  await expect($('h1')).toHaveText('JSON formatter');
  await $(EDITOR).waitForExist();
}

/** Pastes the page's `__jsonDoc` into the empty editor, as a user's paste would. */
async function pasteDoc(): Promise<void> {
  await browser.execute((selector: string) => {
    const page = window as unknown as Page;
    const box = document.querySelector<HTMLElement>(selector);
    if (!box) throw new Error('no input editor');
    if (page.__jsonDoc === undefined) throw new Error('no document to paste');
    box.focus();
    const data = new DataTransfer();
    data.setData('text/plain', page.__jsonDoc);
    box.dispatchEvent(
      new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }),
    );
  }, EDITOR);
}

async function paste(text: string): Promise<void> {
  await browser.execute((text: string) => {
    (window as unknown as Page).__jsonDoc = text;
  }, text);
  await pasteDoc();
}

/** A section's text, with its whitespace run together. */
function textOf(selector: string): Promise<string> {
  return browser.execute(
    (selector: string) =>
      document.querySelector(selector)?.textContent?.replace(/\s+/g, ' ').trim() ?? '',
    selector,
  );
}

/** The Result's whole text, read from its CodeMirror viewer. */
function resultText(): Promise<string> {
  return browser.execute((selector: string) => {
    const lines = document.querySelectorAll(`${selector} .cm-line`);
    return [...lines].map((line) => line.textContent ?? '').join('\n');
  }, RESULT);
}

async function waitForResult(expected: string, what: string): Promise<void> {
  await browser.waitUntil(async () => (await resultText()) === expected, {
    timeoutMsg: `the Result did not show ${what}; it showed ${JSON.stringify(await resultText())}`,
  });
}

async function pickMode(mode: 'format' | 'minify' | 'validate'): Promise<void> {
  await $(`input[value="${mode}"]`).click();
  await expect($(`input[value="${mode}"]`)).toBeSelected();
}

/**
 * Presses `button` in `section` and waits for the copy to settle. The button
 * calls `copy_text` and says Copied only once it resolves, and Copy failed
 * when it rejects (lib/CopyButton.svelte); the page can't watch the call
 * itself, since Tauri's `invoke` can't be wrapped.
 */
async function copyFrom(section: string, button: string): Promise<void> {
  await $(section).$(`button=${button}`).click();
  const settled = () => $(section).$('button=Copied').isExisting();
  const failed = () => $(section).$('button=Copy failed').isExisting();
  await browser.waitUntil(async () => (await settled()) || (await failed()), {
    timeout: LARGE_RUN_MS,
    interval: 100,
    timeoutMsg: `"${button}" never said Copied or Copy failed`,
  });
  expect(await failed()).toBe(false);
}

/**
 * The OS clipboard's text, read by the OS's own tool, or null where the
 * runner has none (CI's Linux image has no xclip). It checks that a small
 * copy carried the right text; X11 can't hand over copies over about 16 MB
 * (#189), so large copies are checked by copy_text resolving.
 */
function readClipboard(): string | null {
  const reader: [string, string[]] =
    process.platform === 'win32'
      ? [
          'powershell.exe',
          [
            '-NoProfile',
            '-NonInteractive',
            '-Command',
            '[Console]::OutputEncoding = [Text.Encoding]::UTF8; Get-Clipboard -Raw',
          ],
        ]
      : process.platform === 'darwin'
        ? ['pbpaste', []]
        : ['xclip', ['-o', '-selection', 'clipboard', '-t', 'UTF8_STRING']];
  try {
    const text = execFileSync(reader[0], reader[1], { encoding: 'utf8', timeout: 15_000 });
    // PowerShell ends its output with a line break of its own.
    return process.platform === 'win32' ? text.replace(/\r?\n$/, '') : text;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return null;
    throw error;
  }
}

/** Checks the clipboard holds `expected`, where the runner can read it. */
function expectClipboard(expected: string): void {
  const text = readClipboard();
  if (text === null) {
    console.log('json: no clipboard reader on this runner; Copied is the check');
    return;
  }
  expect(text).toBe(expected);
}

/** Whether the Result's preview is the start of the pasted document. */
function previewMatchesDoc(): Promise<boolean> {
  return browser.execute((selector: string) => {
    const preview = document.querySelector(`${selector} pre`)?.textContent ?? '';
    const doc = (window as unknown as Page).__jsonDoc ?? '';
    return preview.length > 0 && doc.startsWith(preview);
  }, RESULT);
}

/**
 * Starts recording the longest main-thread task. WebView2 reports long tasks
 * (`PerformanceObserver('longtask')`); WebKit (macOS) and WebKitGTK (Linux)
 * have no such entry type, so there it is the longest gap between animation
 * frames, which a busy main thread holds back.
 */
async function startProbe(): Promise<void> {
  await browser.execute(() => {
    const page = window as unknown as Page;
    page.__probe?.stop();
    if (PerformanceObserver.supportedEntryTypes?.includes('longtask')) {
      const probe = { kind: 'longtask' as const, longest: 0, stop: () => observer.disconnect() };
      const observer = new PerformanceObserver((list) => {
        for (const entry of list.getEntries())
          probe.longest = Math.max(probe.longest, entry.duration);
      });
      observer.observe({ type: 'longtask' });
      page.__probe = probe;
      return;
    }
    let running = true;
    let last = performance.now();
    const probe = { kind: 'frames' as const, longest: 0, stop: () => (running = false) };
    const frame = (now: number) => {
      probe.longest = Math.max(probe.longest, now - last);
      last = now;
      if (running) requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
    page.__probe = probe;
  });
  // Let the frame probe see a frame before the work starts.
  await browser.pause(100);
}

/** Stops the probe after a last quiet moment and returns what it saw. */
async function stopProbe(): Promise<{ kind: string; longest: number }> {
  // A long task is reported, and a held-back frame drawn, after it ends.
  await browser.pause(300);
  return browser.execute(() => {
    const probe = (window as unknown as Page).__probe;
    if (!probe) throw new Error('no probe running');
    probe.stop();
    return { kind: probe.kind, longest: Math.round(probe.longest) };
  });
}

/**
 * Puts a JSON array of records of exactly `bytes` UTF-8 bytes in the page's
 * `__jsonDoc`: minified on one line, or pretty-printed with two spaces, the
 * format's default, so formatting gives the same size back.
 */
async function buildDoc(bytes: number, style: 'minified' | 'pretty'): Promise<number> {
  return browser.execute(
    (bytes: number, style: string) => {
      const space = style === 'pretty' ? 2 : undefined;
      // Each record: escapes, 2-, 3- and 4-byte UTF-8, every number form, and nesting.
      const record = (id: number) =>
        JSON.stringify(
          {
            id,
            name: `item ${id} "quoted" \\ é 中 😀`,
            tags: ['a', 'b'],
            ok: id % 2 === 0,
            none: null,
            n: { v: id / 8, e: -1.5e-7, big: 1234567890123 },
            empty: {},
          },
          null,
          space,
        );
      const encoder = new TextEncoder();
      const parts: string[] = [];
      const sep = space ? ',\n  ' : ',';
      let size = 2 + (space ? 4 : 0); // "[" "]" and, when pretty, their line breaks
      for (let id = 0; ; id++) {
        const next = space ? record(id).replace(/\n/g, '\n  ') : record(id);
        const add = encoder.encode(next).length + (parts.length ? sep.length : 0);
        if (size + add > bytes - 64) break;
        parts.push(next);
        size += add;
      }
      // A last record pads the document to exactly `bytes`.
      const padding = (n: number) =>
        space ? `{\n    "pad": "${'x'.repeat(n)}"\n  }` : `{"pad":"${'x'.repeat(n)}"}`;
      const pad = bytes - size - sep.length - encoder.encode(padding(0)).length;
      parts.push(padding(pad));
      const doc = space ? `[\n  ${parts.join(sep)}\n]` : `[${parts.join(sep)}]`;
      (window as unknown as Page).__jsonDoc = doc;
      return encoder.encode(doc).length;
    },
    bytes,
    style,
  );
}

describe('JSON formatter', () => {
  // Every spec drives the same app, so the indent goes back to its default.
  after(async () => {
    await openTool();
    await selectOption('#opt-json-indent', 'two_spaces');
  });

  it('formats live, with each indent, and copies the result through copy_text', async () => {
    await openTool();
    // Live in the language band: no Run button.
    await expect($('main').$('button=Run')).not.toBeExisting();
    await paste(
      '{"name":"Navaja","tags":["rust","svelte"],"big":123456789012345678901234567890,"e":1E400,"esc":"\\u00e9"}',
    );
    const two = [
      '{',
      '  "name": "Navaja",',
      '  "tags": [',
      '    "rust",',
      '    "svelte"',
      '  ],',
      '  "big": 123456789012345678901234567890,',
      '  "e": 1E400,',
      '  "esc": "\\u00e9"',
      '}',
    ].join('\n');
    await waitForResult(two, 'the document with two spaces');
    await expect($(PROBLEMS)).toHaveText(expect.stringContaining('No problems found.'));

    await selectOption('#opt-json-indent', 'four_spaces');
    const four = two.replace(/^( +)/gm, (spaces) => spaces.repeat(2));
    await waitForResult(four, 'the document with four spaces');
    await screenshot('json-format-four-spaces');

    await copyFrom(RESULT, 'Copy');
    expectClipboard(four);

    await selectOption('#opt-json-indent', 'tab');
    await waitForResult(
      four.replace(/^( {4})+/gm, (spaces) => '\t'.repeat(spaces.length / 4)),
      'the document with tabs',
    );
  });

  it('minifies and validates live', async () => {
    await pickMode('minify');
    await expect($('#opt-json-indent')).not.toBeExisting();
    const minified =
      '{"name":"Navaja","tags":["rust","svelte"],"big":123456789012345678901234567890,"e":1E400,"esc":"\\u00e9"}';
    await waitForResult(minified, 'the minified document');
    await copyFrom(RESULT, 'Copy');
    expectClipboard(minified);

    await pickMode('validate');
    await browser.waitUntil(async () => (await resultText()) === '', {
      timeoutMsg: 'validate still showed a result',
    });
    await expect($(PROBLEMS)).toHaveText(expect.stringContaining('No problems found.'));
    await screenshot('json-validate-ok');
  });

  it('shows a problem at its line and column', async () => {
    await openTool();
    await paste('{\n  "a": 1,\n  "b" 2\n}');
    // "3:7" on screen, and "Line 3, column 7" for screen readers.
    await browser.waitUntil(async () => (await textOf(PROBLEMS)).includes('Line 3, column 7'), {
      timeoutMsg: `no problem at line 3, column 7; Problems showed ${JSON.stringify(await textOf(PROBLEMS))}`,
    });
    expect(await textOf(PROBLEMS)).toContain('3:7');
    await expect($(RESULT).$('button=Copy')).not.toBeExisting();
    await screenshot('json-problem-line-3-column-7');
  });

  it('takes a 10 MiB single-line document with no task over 1 s', async () => {
    await openTool();
    const bytes = await buildDoc(10 * MIB, 'minified');
    expect(bytes).toBe(10 * MIB);

    await startProbe();
    const started = Date.now();
    await pasteDoc();
    // Over 1 MiB the editor holds it as plain text and offers Run.
    await expect($('main').$('p*=Large text')).toBeDisplayed();
    await $('main').$('button=Run').click();
    await $(RESULT).$('button=Copy all').waitForDisplayed({ timeout: LARGE_RUN_MS });
    const ms = Date.now() - started;
    const probe = await stopProbe();
    console.log(
      `json, 10 MiB single line: paste, Run and result in ${ms} ms; longest main-thread ` +
        `${probe.kind === 'longtask' ? 'long task' : 'gap between frames'}: ${probe.longest} ms`,
    );
    await screenshot('json-10-mib-single-line');
    expect(await textOf(PROBLEMS)).toContain('No problems found.');
    expect(probe.longest).toBeLessThan(LONG_TASK_LIMIT_MS);
  });

  it('formats a 50 MiB document and copies the whole result', async () => {
    await openTool();
    // Pretty-printed with two spaces, so its formatted result is 50 MiB too,
    // under the 64 MiB copy cap (architecture §5). A minified 50 MiB
    // document can't be formatted: its result would pass the cap (ADR 0006,
    // and the next test).
    const bytes = await buildDoc(50 * MIB, 'pretty');
    expect(bytes).toBe(50 * MIB);

    const started = Date.now();
    await pasteDoc();
    await expect($('main').$('p*=Too large to edit here')).toBeDisplayed();
    await $('main').$('button=Run').click();
    await $(RESULT).$('button=Copy all').waitForDisplayed({ timeout: LARGE_RUN_MS });
    const formatted = Date.now() - started;
    await screenshot('json-50-mib-formatted');
    // The result is the whole document again, so it is shown as a preview of its start.
    await expect($(RESULT).$('p*=Too large to show whole (50.0 MB)')).toBeDisplayed();
    expect(await previewMatchesDoc()).toBe(true);
    expect(await textOf(PROBLEMS)).toContain('No problems found.');

    const copyStarted = Date.now();
    await copyFrom(RESULT, 'Copy all');
    console.log(
      `json, 50 MiB: paste, Run and result in ${formatted} ms; Copy all resolved in ` +
        `${Date.now() - copyStarted} ms`,
    );
  });

  it('minifies a 50 MiB minified document, whose formatted result would pass the cap', async () => {
    await openTool();
    const bytes = await buildDoc(50 * MIB, 'minified');
    expect(bytes).toBe(50 * MIB);
    await pasteDoc();
    await expect($('main').$('p*=Too large to edit here')).toBeDisplayed();

    await $('main').$('button=Run').click();
    await browser.waitUntil(async () => (await textOf(PROBLEMS)).includes('64 MiB'), {
      timeout: LARGE_RUN_MS,
      timeoutMsg: `format did not stop at the output limit; Problems showed ${JSON.stringify(await textOf(PROBLEMS))}`,
    });
    await screenshot('json-50-mib-minified-format-limit');

    await pickMode('minify');
    await $('main').$('button=Run').click();
    await $(RESULT).$('button=Copy all').waitForDisplayed({ timeout: LARGE_RUN_MS });
    expect(await previewMatchesDoc()).toBe(true);
    await copyFrom(RESULT, 'Copy all');
    await pickMode('format');
  });
});
