import { language } from '@codemirror/language';
import { jsonLanguage } from '@codemirror/lang-json';
import { EditorSelection } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { createEvent, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Diagnostic } from '$bindings/Diagnostic';
import type { KeyValueRow } from '$bindings/KeyValueRow';
import type { OutputSpec } from '$bindings/OutputSpec';
import { routeOutputCopies } from '$lib/copy';
import { expectNoAxeViolations } from '../test/axe';
import { BINARY_WHOLE_MAX_CHARS, EDITOR_MAX_BYTES, LANGUAGE_MAX_BYTES } from '../editor/size';
import { mockApp } from '../test/fixtures';
import OutputView from './OutputView.svelte';

const keyValue: OutputSpec = { key: 'claims', label: 'Claims', format: { kind: 'key_value' } };
const text: OutputSpec = { key: 'uuids', label: 'UUIDs', format: { kind: 'text' } };
const diagnostics: OutputSpec = {
  key: 'problems',
  label: 'Problems',
  format: { kind: 'diagnostics' },
};
const binary: OutputSpec = { key: 'bytes', label: 'Bytes', format: { kind: 'binary' } };
const code: OutputSpec = {
  key: 'output',
  label: 'Formatted',
  format: { kind: 'code', lang: 'json' },
};

/** JSON of at least `bytes` UTF-8 bytes, on lines of 64 characters. */
const jsonOf = (bytes: number) =>
  '[\n' + `  "${'x'.repeat(58)}",\n`.repeat(Math.ceil(bytes / 64)) + '  ""\n]';

const viewer = (name = 'Formatted') => screen.getByRole('textbox', { name });
const viewOf = (box: HTMLElement) => {
  const view = EditorView.findFromDOM(box);
  if (!view) throw new Error('no EditorView');
  return view;
};

/** copy_text's refusal over 64 MiB (app/src-tauri/src/clipboard.rs). */
const COPY_MAX_BYTES = 64 * 2 ** 20;
const rustCopy = (args: Record<string, unknown>) => {
  if (String(args.text).length > COPY_MAX_BYTES) throw 'text is too large to copy';
  return null;
};

const secretRow = (value: string): KeyValueRow[] => [{ key: 'token', value, secret: true }];

const diagnostic = (d: Partial<Diagnostic>): Diagnostic => ({
  severity: 'error',
  code: 'json.syntax',
  message: 'Unexpected token.',
  line: null,
  column: null,
  details: null,
  ...d,
});

/** The output's own region, so a test reads only what OutputView rendered. */
const region = (name: string) => screen.getByRole('region', { name });
/** Rendered text with runs of whitespace as one space, as it reads on screen. */
const shown = (el: Element) => (el.textContent ?? '').replace(/\s+/g, ' ');
/** What a sighted user reads: `shown` without screen-reader-only text, trimmed. */
const seen = (el: Element) => {
  const copy = el.cloneNode(true) as Element;
  copy.querySelectorAll('.sr-only').forEach((n) => n.remove());
  return shown(copy).trim();
};

function select(start: Node, end: Node = start) {
  const range = document.createRange();
  range.setStartBefore(start);
  range.setEndAfter(end);
  window.getSelection()?.removeAllRanges();
  window.getSelection()?.addRange(range);
}

const copiedTexts = (calls: { cmd: string; args: unknown }[]) =>
  calls.filter((c) => c.cmd === 'copy_text').map((c) => c.args);

describe('OutputView', () => {
  let unroute: () => void;
  beforeEach(() => (unroute = routeOutputCopies()));
  afterEach(() => {
    unroute();
    window.getSelection()?.removeAllRanges();
  });

  it('masks secrets again when a new result arrives', async () => {
    mockApp({});
    const view = render(OutputView, { toolId: 'jwt', spec: keyValue, value: secretRow('first') });
    expect(screen.queryByText('first')).toBeNull();
    await expectNoAxeViolations();
    // Unselectable, so secrets never reach the X11/Wayland primary selection.
    expect(screen.getByLabelText('Hidden value').parentElement?.classList).toContain('select-none');

    await fireEvent.click(screen.getByRole('button', { name: 'Reveal' }));
    expect(screen.getByText('first')).toBeTruthy();
    expect(screen.getByText('first').classList).toContain('select-none');
    await expectNoAxeViolations();

    await view.rerender({ value: secretRow('second') });
    expect(screen.queryByText('second')).toBeNull();
    expect(screen.getByLabelText('Hidden value')).toBeTruthy();
  });

  it('copies a secret row without revealing it', async () => {
    const calls = mockApp({});
    render(OutputView, { toolId: 'jwt', spec: keyValue, value: secretRow('s3cret') });

    await fireEvent.click(screen.getByRole('button', { name: 'Copy: token' }));

    await vi.waitFor(() => expect(copiedTexts(calls)).toEqual([{ text: 's3cret' }]));
    expect(screen.queryByText('s3cret')).toBeNull();
  });

  it('routes a native copy of the output through copy_text', async () => {
    const calls = mockApp({});
    render(OutputView, { toolId: 'uuid', spec: text, value: 'abc-123' });
    await expectNoAxeViolations();

    const output = screen.getByText('abc-123');
    select(output);
    const copy = createEvent.copy(output);
    await fireEvent(output, copy);

    expect(copy.defaultPrevented).toBe(true);
    expect(copiedTexts(calls)).toEqual([{ text: 'abc-123' }]);
  });

  it('routes a native copy from Code output through copy_text, whole', async () => {
    const calls = mockApp({});
    const value = '{\n  "a": 1,\n  "b": [2, 3]\n}';
    render(OutputView, { toolId: 'json', spec: code, value });
    const view = viewOf(viewer());
    view.dispatch({ selection: EditorSelection.single(0, value.length) });

    const copy = createEvent.copy(view.contentDOM);
    await fireEvent(view.contentDOM, copy);

    expect(copy.defaultPrevented).toBe(true);
    expect(copiedTexts(calls)).toEqual([{ text: value }]);
  });

  it('routes a copy whose selection starts outside the output', async () => {
    const calls = mockApp({});
    const before = document.createElement('nav');
    before.textContent = 'Tools';
    document.body.prepend(before);
    render(OutputView, { toolId: 'uuid', spec: text, value: 'abc-123' });

    // Like Ctrl+A on a tool page: the event fires where the selection starts.
    select(before, screen.getByText('abc-123'));
    const copy = createEvent.copy(before);
    await fireEvent(before, copy);

    expect(copy.defaultPrevented).toBe(true);
    expect(copiedTexts(calls)).toHaveLength(1);
    before.remove();
  });

  it('leaves copies that do not touch any output native', async () => {
    const calls = mockApp({});
    const elsewhere = document.createElement('p');
    elsewhere.textContent = 'not output';
    document.body.append(elsewhere);
    render(OutputView, { toolId: 'uuid', spec: text, value: 'abc-123' });

    select(elsewhere);
    const copy = createEvent.copy(elsewhere);
    await fireEvent(elsewhere, copy);

    expect(copy.defaultPrevented).toBe(false);
    expect(copiedTexts(calls)).toEqual([]);
    elsewhere.remove();
  });

  it('shows a dash for null, with no axe violations', async () => {
    mockApp({});
    for (const spec of [text, code, keyValue, diagnostics, binary]) {
      const view = render(OutputView, { toolId: 'json', spec, value: null });
      expect(region(spec.label).textContent).toContain('—');
      expect(region(spec.label).querySelector('button, pre, table, ul')).toBeNull();
      await expectNoAxeViolations();
      view.unmount();
    }
  });

  it('says an unknown output kind needs a newer Navaja', async () => {
    mockApp({});
    // A kind from a newer core: the shell must not break on it.
    const spec = {
      key: 'chart',
      label: 'Chart',
      format: { kind: 'chart' },
    } as unknown as OutputSpec;
    render(OutputView, { toolId: 'json', spec, value: [1, 2] });
    expect(region('Chart').textContent).toContain('This output needs a newer version of Navaja.');
    await expectNoAxeViolations();
  });

  describe('Text output', () => {
    it('shows the text in a focusable box and copies it through copy_text', async () => {
      const calls = mockApp({});
      render(OutputView, { toolId: 'uuid', spec: text, value: 'abc-123' });
      const box = screen.getByText('abc-123');
      // Focusable so a keyboard user can scroll a long output.
      expect(box.tabIndex).toBe(0);
      await expectNoAxeViolations();

      await fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
      await vi.waitFor(() => expect(copiedTexts(calls)).toEqual([{ text: 'abc-123' }]));
      await expectNoAxeViolations();
    });
  });

  describe('KeyValue output', () => {
    const rows: KeyValueRow[] = [
      { key: 'alg', value: 'HS256', note: 'HMAC with SHA-256', secret: false },
      { key: 'sub', value: '1234567890', secret: false },
      { key: 'secret', value: 'hunter2', secret: true },
    ];

    it('shows each row with its note, and copies one row through copy_text', async () => {
      const calls = mockApp({});
      render(OutputView, { toolId: 'jwt', spec: keyValue, value: rows });

      expect(screen.getByRole('rowheader', { name: 'alg' })).toBeTruthy();
      expect(screen.getByText('HS256')).toBeTruthy();
      expect(screen.getByText('HMAC with SHA-256')).toBeTruthy();
      // One Copy per row, each named by its key.
      expect(screen.getAllByRole('button', { name: /^Copy: / })).toHaveLength(3);
      await expectNoAxeViolations();

      await fireEvent.click(screen.getByRole('button', { name: 'Copy: sub' }));
      await vi.waitFor(() => expect(copiedTexts(calls)).toEqual([{ text: '1234567890' }]));
      await expectNoAxeViolations();
    });

    it('shows Copy failed on the row when copy_text refuses', async () => {
      mockApp({
        commands: {
          copy_text: () => {
            throw 'clipboard unavailable';
          },
        },
      });
      render(OutputView, { toolId: 'jwt', spec: keyValue, value: rows });

      await fireEvent.click(screen.getByRole('button', { name: 'Copy: alg' }));

      const button = screen.getByRole('button', { name: 'Copy: alg' });
      await vi.waitFor(() => expect(button.textContent).toContain('Copy failed'));
      // The button keeps its name, so the failure is announced on its own.
      expect(button.nextElementSibling?.getAttribute('aria-live')).toBe('polite');
      expect(button.nextElementSibling?.textContent).toBe('Copy failed');
      await expectNoAxeViolations();
    });
  });

  describe('Diagnostics output', () => {
    it('shows line:column, or neither when there is no line', async () => {
      mockApp({});
      const items = [
        diagnostic({ line: 3, column: 7 }),
        diagnostic({ severity: 'warning', message: 'Trailing comma.', line: 12 }),
        diagnostic({ severity: 'info', message: 'Checked every object.' }),
        // A column without a line names no place.
        diagnostic({ severity: 'info', message: 'Column only.', column: 4 }),
      ];
      render(OutputView, { toolId: 'json', spec: diagnostics, value: items });

      // Visible text: the place, in the order line:column, or none.
      expect(screen.getAllByRole('listitem').map(seen)).toEqual([
        'Error 3:7 Unexpected token.',
        'Warning 12 Trailing comma.',
        'Info Checked every object.',
        'Info Column only.',
      ]);
      await expectNoAxeViolations();
    });

    it('names the place in words for screen readers', () => {
      mockApp({});
      render(OutputView, {
        toolId: 'json',
        spec: diagnostics,
        value: [diagnostic({ line: 3, column: 7 }), diagnostic({ line: 5 })],
      });

      const items = screen.getAllByRole('listitem');
      expect(items.map((li) => li.querySelector('[aria-hidden="true"]')?.textContent)).toEqual([
        '3:7',
        '5',
      ]);
      expect(items.map((li) => li.querySelector('.sr-only')?.textContent)).toEqual([
        'Line 3, column 7',
        'Line 5',
      ]);
    });

    it('labels each severity in words, not by colour alone', async () => {
      mockApp({});
      render(OutputView, {
        toolId: 'json',
        spec: diagnostics,
        value: [
          diagnostic({ severity: 'error' }),
          diagnostic({ severity: 'warning', message: 'Duplicate key.' }),
          diagnostic({ severity: 'info', message: 'Checked 2 objects.' }),
        ],
      });

      const items = screen.getAllByRole('listitem');
      expect(items.map((li) => li.querySelector('.font-medium')?.textContent)).toEqual([
        'Error',
        'Warning',
        'Info',
      ]);
      // Colour only adds to the word.
      expect(items.map((li) => li.classList.contains('text-danger'))).toEqual([true, false, false]);
      await expectNoAxeViolations();
    });

    it('shows the message for the code, from its English fallback', () => {
      mockApp({});
      render(OutputView, {
        toolId: 'json',
        spec: diagnostics,
        value: [diagnostic({ code: 'json.syntax', message: 'Expected a comma.' })],
      });
      expect(screen.getByRole('listitem').textContent).toContain('Expected a comma.');
    });

    it('says so when there are no problems', async () => {
      mockApp({});
      render(OutputView, { toolId: 'json', spec: diagnostics, value: [] });
      expect(screen.queryByRole('list')).toBeNull();
      expect(region('Problems').textContent).toContain('No problems found.');
      await expectNoAxeViolations();
    });
  });

  describe('Binary output', () => {
    it('shows the length and the hex, and Copy hex copies it through copy_text', async () => {
      const calls = mockApp({});
      render(OutputView, { toolId: 'base64', spec: binary, value: { len: 3, hex: 'ff00a1' } });

      expect(shown(region('Bytes'))).toContain('Binary data · 3 bytes');
      const hex = screen.getByText('ff00a1');
      expect(hex.tabIndex).toBe(0);
      await expectNoAxeViolations();

      await fireEvent.click(screen.getByRole('button', { name: 'Copy hex' }));
      await vi.waitFor(() => expect(copiedTexts(calls)).toEqual([{ text: 'ff00a1' }]));
      await expectNoAxeViolations();
    });

    it('says one byte, not one bytes', () => {
      mockApp({});
      render(OutputView, { toolId: 'base64', spec: binary, value: { len: 1, hex: '0a' } });
      expect(shown(region('Bytes'))).toContain('Binary data · 1 byte ');
      expect(shown(region('Bytes'))).not.toContain('1 bytes');
    });

    it('shows a preview over 256 KiB of hex, and Copy hex copies all of it', async () => {
      const calls = mockApp({});
      const len = BINARY_WHOLE_MAX_CHARS / 2 + 1;
      const hex = 'ab'.repeat(len);
      render(OutputView, { toolId: 'base64', spec: binary, value: { len, hex } });

      expect(screen.getByText(/Too large to show whole \(0\.3 MB\)/)).toBeTruthy();
      expect(document.querySelector('pre')?.textContent).toHaveLength(4000);
      await expectNoAxeViolations();

      await fireEvent.click(screen.getByRole('button', { name: 'Copy hex' }));
      await vi.waitFor(() => expect(copiedTexts(calls)).toEqual([{ text: hex }]));
    });

    it('shows up to 256 KiB of hex whole', () => {
      mockApp({});
      const len = BINARY_WHOLE_MAX_CHARS / 2;
      render(OutputView, { toolId: 'base64', spec: binary, value: { len, hex: 'ab'.repeat(len) } });
      expect(screen.queryByText(/Too large to show whole/)).toBeNull();
      expect(document.querySelector('pre')?.textContent).toHaveLength(BINARY_WHOLE_MAX_CHARS);
    });
  });

  describe('Code output', () => {
    it('shows read-only CodeMirror with the lang hint up to 1 MiB', async () => {
      const calls = mockApp({});
      const value = '{"a": [1, 2]}';
      render(OutputView, { toolId: 'json', spec: code, value });

      const box = viewer();
      // Not editable: the data-folder check's canary skips it.
      expect(box.getAttribute('contenteditable')).toBe('false');
      expect(box.getAttribute('aria-readonly')).toBe('true');
      expect(box.tabIndex).toBe(0);
      const view = viewOf(box);
      expect(view.state.doc.toString()).toBe(value);
      expect(view.state.facet(language)).toBe(jsonLanguage);
      expect(box.closest('[data-output]')).toBeTruthy();
      await expectNoAxeViolations();

      await fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
      await vi.waitFor(() => expect(copiedTexts(calls)).toEqual([{ text: value }]));
    });

    it('shows 1 to 10 MiB whole, as plain text', async () => {
      mockApp({});
      const value = jsonOf(LANGUAGE_MAX_BYTES);
      render(OutputView, { toolId: 'json', spec: code, value });

      const view = viewOf(viewer());
      expect(view.state.doc.length).toBe(value.length);
      expect(view.state.facet(language)).toBeNull();
      expect(screen.queryByRole('button', { name: 'Copy all' })).toBeNull();
      await expectNoAxeViolations();
    });

    it('keeps the line endings of the output in what it copies', async () => {
      const calls = mockApp({});
      const value = 'a\r\nb\r\n';
      render(OutputView, { toolId: 'json', spec: code, value });
      const view = viewOf(viewer());
      view.dispatch({ selection: EditorSelection.single(0, view.state.doc.length) });

      await fireEvent(view.contentDOM, createEvent.copy(view.contentDOM));

      expect(copiedTexts(calls)).toEqual([{ text: value }]);
    });

    it('shows a preview over 10 MiB, and Copy all copies the whole value', async () => {
      const calls = mockApp({});
      const value = jsonOf(EDITOR_MAX_BYTES + 1);
      render(OutputView, { toolId: 'json', spec: code, value });

      expect(document.querySelector('.cm-editor')).toBeNull();
      expect(screen.getByText(/Too large to show whole \(10\.0 MB\)/)).toBeTruthy();
      expect(document.querySelector('pre')?.textContent).toHaveLength(4000);
      expect(screen.getByRole('region', { name: 'Formatted' })).toBeTruthy();
      await expectNoAxeViolations();

      await fireEvent.click(screen.getByRole('button', { name: 'Copy all' }));
      await vi.waitFor(() => expect(copiedTexts(calls)).toHaveLength(1));
      // Compared without printing 10 MiB on failure.
      expect((copiedTexts(calls)[0] as { text: string }).text === value).toBe(true);
    });

    it("shows Copy failed for an output over copy_text's 64 MiB cap", async () => {
      const calls = mockApp({ commands: { copy_text: rustCopy } });
      const value = 'x'.repeat(COPY_MAX_BYTES + 1);
      render(OutputView, { toolId: 'json', spec: code, value });

      await fireEvent.click(screen.getByRole('button', { name: 'Copy all' }));

      expect(await screen.findByRole('button', { name: 'Copy failed' })).toBeTruthy();
      expect(copiedTexts(calls)).toHaveLength(1);
    });

    it('gives each new value a new viewer', async () => {
      mockApp({});
      const view = render(OutputView, { toolId: 'json', spec: code, value: '1' });
      await view.rerender({ value: '[2]' });
      expect(viewOf(viewer()).state.doc.toString()).toBe('[2]');
      await view.rerender({ value: jsonOf(EDITOR_MAX_BYTES + 1) });
      expect(document.querySelector('.cm-editor')).toBeNull();
      await view.rerender({ value: '3' });
      expect(viewOf(viewer()).state.doc.toString()).toBe('3');
    });
  });
});
