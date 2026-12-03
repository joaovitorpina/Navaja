import { insertNewline, selectAll } from '@codemirror/commands';
import { language } from '@codemirror/language';
import { jsonLanguage } from '@codemirror/lang-json';
import { forEachDiagnostic } from '@codemirror/lint';
import { Text } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { createEvent, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Diagnostic } from '$bindings/Diagnostic';
import { routeOutputCopies } from '$lib/copy';
import { expectNoAxeViolations } from '../test/axe';
import { mockApp } from '../test/fixtures';
import { markersFor } from './codemirror';
import InputEditor from './InputEditor.svelte';
import { EDITOR_MAX_BYTES, LANGUAGE_MAX_BYTES } from './size';

const MIB = 2 ** 20;
/** Text of `bytes` UTF-8 bytes, on lines of 64 characters. */
const textOf = (bytes: number) =>
  ('x'.repeat(63) + '\n').repeat(Math.floor(bytes / 64)) + 'y'.repeat(bytes % 64);

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const editorBox = () => screen.getByRole('textbox', { name: 'Input' });
const viewOf = (box: HTMLElement) => {
  const view = EditorView.findFromDOM(box);
  if (!view) throw new Error('no EditorView');
  return view;
};

/** A paste of `text` into the editor, as the webview delivers it. */
function paste(target: HTMLElement, text: string) {
  const event = createEvent.paste(target);
  Object.defineProperty(event, 'clipboardData', { value: { getData: () => text } });
  return fireEvent(target, event);
}

/** A diagnostic as Rust sends it. */
const problem = (
  line: number | null,
  column: number | null,
  severity: Diagnostic['severity'] = 'error',
): Diagnostic => ({
  severity,
  code: 'tool.json.parse',
  message: `Problem at ${line}:${column}`,
  line,
  column,
  details: null,
});

/** The editor's markers: their range, severity and message. */
function markersOf(view: EditorView) {
  const found: { from: number; to: number; severity: string; message: string }[] = [];
  forEachDiagnostic(view.state, (d, from, to) =>
    found.push({ from, to, severity: d.severity, message: d.message }),
  );
  return found;
}

const copiedTexts = (calls: { cmd: string; args: Record<string, unknown> }[]) =>
  calls.filter((c) => c.cmd === 'copy_text').map((c) => c.args.text as string);

describe('InputEditor', () => {
  it('has JSON support and live changes up to 1 MiB', async () => {
    mockApp({});
    const onchange = vi.fn();
    render(InputEditor, { value: '{"a": 1}', lang: 'json', onchange });

    const view = viewOf(editorBox());
    expect(view.state.facet(language)).toBe(jsonLanguage);
    expect(screen.queryByRole('button', { name: 'Run' })).toBeNull();
    await expectNoAxeViolations();

    view.dispatch({ changes: { from: 0, insert: ' ' }, userEvent: 'input.type' });
    expect(onchange).toHaveBeenLastCalledWith(' {"a": 1}');
  });

  it('edits 1 to 10 MiB as plain text, with a Run button', async () => {
    mockApp({});
    const onrun = vi.fn();
    const onchange = vi.fn();
    const text = textOf(LANGUAGE_MAX_BYTES + 1);
    render(InputEditor, { value: text, lang: 'json', onrun, onchange });

    const view = viewOf(editorBox());
    expect(view.state.facet(language)).toBeNull();
    await expectNoAxeViolations();

    view.dispatch({ changes: { from: 0, insert: 'z' }, userEvent: 'input.type' });
    expect(onchange).not.toHaveBeenCalled();
    const run = screen.getByRole('button', { name: 'Run' });
    await fireEvent.click(run);
    expect(onrun).toHaveBeenCalledWith('z' + text, run);
  });

  it('drops language support when the text grows past 1 MiB, and gets it back', async () => {
    mockApp({});
    render(InputEditor, { value: '[]', lang: 'json' });
    const view = viewOf(editorBox());

    view.dispatch({ changes: { from: 1, insert: textOf(MIB) }, userEvent: 'input.paste' });
    expect(await screen.findByRole('button', { name: 'Run' })).toBeTruthy();
    await vi.waitFor(() => expect(view.state.facet(language)).toBeNull());

    view.dispatch({ changes: { from: 1, to: view.state.doc.length - 1 } });
    await vi.waitFor(() => expect(view.state.facet(language)).toBe(jsonLanguage));
    expect(screen.queryByRole('button', { name: 'Run' })).toBeNull();
  });

  it('keeps text over 10 MiB out of the editor, with a preview and Copy all', async () => {
    const calls = mockApp({});
    const onrun = vi.fn();
    const text = textOf(EDITOR_MAX_BYTES + 1);
    render(InputEditor, { value: text, onrun });

    expect(screen.queryByRole('textbox')).toBeNull();
    expect(document.querySelector('.cm-editor')).toBeNull();
    expect(screen.getByRole('region', { name: 'Input' })).toBeTruthy();
    expect(screen.getByText(/Too large to edit here \(10\.0 MB\)/)).toBeTruthy();
    expect(document.querySelector('pre')?.textContent).toHaveLength(4000);
    await expectNoAxeViolations();

    await fireEvent.click(screen.getByRole('button', { name: 'Copy all' }));
    await vi.waitFor(() => expect(copiedTexts(calls)).toHaveLength(1));
    expect(copiedTexts(calls)[0] === text).toBe(true);

    await fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(onrun.mock.calls[0]?.[0] === text).toBe(true);
  });

  it('takes a paste that passes 10 MiB out of the editor, whole', async () => {
    mockApp({});
    render(InputEditor, { value: 'ab', lang: 'json' });
    const view = viewOf(editorBox());
    view.dispatch({ selection: { anchor: 1 } });
    const pasted = textOf(EDITOR_MAX_BYTES);

    await paste(editorBox(), pasted);

    expect(screen.queryByRole('textbox')).toBeNull();
    expect(document.querySelector('pre')?.textContent?.startsWith('a' + 'x'.repeat(63))).toBe(true);

    await fireEvent.click(screen.getByRole('button', { name: 'Clear' }));
    expect(viewOf(editorBox()).state.doc.toString()).toBe('');
  });

  it('lets a paste that fits go into the editor', async () => {
    mockApp({});
    render(InputEditor, { value: '' });
    await paste(editorBox(), 'hello');
    expect(viewOf(editorBox()).state.doc.toString()).toBe('hello');
  });

  it("names the text box with the view's label", () => {
    mockApp({});
    render(InputEditor, { value: '', label: 'JSON to format', placeholder: 'Paste JSON' });
    expect(screen.getByRole('textbox', { name: 'JSON to format' })).toBeTruthy();
  });

  describe('line endings', () => {
    it('keeps the CRLFs of its starting text, and Enter types one', () => {
      mockApp({});
      const onchange = vi.fn();
      render(InputEditor, { value: 'a\r\nb', onchange });
      const view = viewOf(editorBox());
      view.dispatch({ selection: { anchor: view.state.doc.length } });

      insertNewline(view);

      expect(onchange).toHaveBeenLastCalledWith('a\r\nb\r\n');
    });

    it('takes the line ending of a paste into an empty editor', async () => {
      mockApp({});
      const onchange = vi.fn();
      render(InputEditor, { value: '', onchange });

      await paste(editorBox(), 'one\r\ntwo\r\n');

      expect(onchange).toHaveBeenLastCalledWith('one\r\ntwo\r\n');
    });

    it("converts a mix to the paste's first ending, since CodeMirror stores one", async () => {
      mockApp({});
      const onchange = vi.fn();
      render(InputEditor, { value: '', onchange });

      await paste(editorBox(), 'a\r\nb\nc\rd');

      expect(onchange).toHaveBeenLastCalledWith('a\r\nb\r\nc\r\nd');
    });

    it("gives a paste into existing lines the editor's ending", async () => {
      mockApp({});
      const onchange = vi.fn();
      render(InputEditor, { value: 'x\r\ny', onchange });
      viewOf(editorBox()).dispatch({ selection: { anchor: 1 } });

      await paste(editorBox(), '1\n2');

      expect(onchange).toHaveBeenLastCalledWith('x1\r\n2\r\ny');
    });

    it('takes a new ending from a paste over all of the text', async () => {
      mockApp({});
      const onchange = vi.fn();
      render(InputEditor, { value: 'x\r\ny', onchange });
      selectAll(viewOf(editorBox()));

      await paste(editorBox(), 'p\nq');

      expect(onchange).toHaveBeenLastCalledWith('p\nq');
    });

    it('keeps a paste over 10 MiB exactly as pasted', async () => {
      const calls = mockApp({});
      render(InputEditor, { value: '' });
      const pasted = 'a\r\nb\n'.repeat(EDITOR_MAX_BYTES / 5 + 1);

      await paste(editorBox(), pasted);
      await fireEvent.click(screen.getByRole('button', { name: 'Copy all' }));

      await vi.waitFor(() => expect(copiedTexts(calls)).toHaveLength(1));
      expect(copiedTexts(calls)[0] === pasted).toBe(true);
    });
  });

  describe('diagnostic markers', () => {
    it('marks a diagnostic at its line and column', async () => {
      mockApp({});
      const text = '{\n"a" 1\n}';
      render(InputEditor, {
        value: text,
        lang: 'json',
        diagnostics: { input: text, items: [problem(2, 5)] },
      });
      const view = viewOf(editorBox());

      // Line 2 starts at 2, and its column 5 is the 1.
      await vi.waitFor(() =>
        expect(markersOf(view)).toEqual([
          { from: 6, to: 7, severity: 'error', message: 'Problem at 2:5' },
        ]),
      );
      expect(document.querySelector('.cm-lintRange-error')?.textContent).toBe('1');
      await expectNoAxeViolations();
    });

    it('counts an astral character before the column as two UTF-16 units', async () => {
      mockApp({});
      // "😀" is U+1F600, two UTF-16 units, so x is column 5, not 4.
      const text = '[\n"😀"x]';
      render(InputEditor, {
        value: text,
        lang: 'json',
        diagnostics: { input: text, items: [problem(2, 5)] },
      });
      const view = viewOf(editorBox());

      await vi.waitFor(() => expect(markersOf(view)).toHaveLength(1));
      const [marker] = markersOf(view);
      expect(view.state.sliceDoc(marker?.from, marker?.to)).toBe('x');
    });

    it('marks nothing over 1 MiB, and drops its markers when the text grows past it', async () => {
      mockApp({});
      const large = textOf(LANGUAGE_MAX_BYTES + 1);
      const { unmount } = render(InputEditor, {
        value: large,
        diagnostics: { input: large, items: [problem(1, 1)] },
      });
      await screen.findByRole('button', { name: 'Run' });
      await settle();
      expect(markersOf(viewOf(editorBox()))).toEqual([]);
      unmount();

      render(InputEditor, { value: 'ab', diagnostics: { input: 'ab', items: [problem(1, 1)] } });
      const view = viewOf(editorBox());
      await vi.waitFor(() => expect(markersOf(view)).toHaveLength(1));
      view.dispatch({ changes: { from: 2, insert: textOf(LANGUAGE_MAX_BYTES) } });
      await screen.findByRole('button', { name: 'Run' });
      await vi.waitFor(() => expect(markersOf(view)).toEqual([]));
    });
  });

  describe('markersFor', () => {
    const message = (d: Diagnostic) => d.message;
    const ranges = (text: string, items: Diagnostic[]) =>
      markersFor(Text.of(text.split(/\r\n|\r|\n/)), items, message).map((m) => [m.from, m.to]);

    it('covers the whole line without a column, and skips a diagnostic without a line', () => {
      expect(ranges('ab\ncde', [problem(2, null), problem(null, null)])).toEqual([[3, 6]]);
    });

    it('is a point at the end of a line', () => {
      expect(ranges('ab\ncd', [problem(1, 3), problem(2, 3)])).toEqual([
        [2, 2],
        [5, 5],
      ]);
    });

    it('covers both halves of an astral character at its column', () => {
      expect(ranges('a😀b', [problem(1, 2)])).toEqual([[1, 3]]);
    });

    it('counts CRLF and CR as line ends, as Rust does', () => {
      expect(ranges('a\r\nb\rcd', [problem(3, 2)])).toEqual([[5, 6]]);
    });

    it('moves a place past the text to its end', () => {
      expect(ranges('ab\nc', [problem(9, 9), problem(1, 40)])).toEqual([
        [4, 4],
        [2, 2],
      ]);
    });
  });

  describe('copies', () => {
    let unroute: () => void;
    beforeEach(() => (unroute = routeOutputCopies()));
    afterEach(() => {
      unroute();
      window.getSelection()?.removeAllRanges();
    });

    it('stay native in the editor', async () => {
      const calls = mockApp({});
      render(InputEditor, { value: 'my own text' });
      const output = document.createElement('pre');
      output.setAttribute('data-output', '');
      output.textContent = 'tool output';
      document.body.append(output);
      const box = editorBox();
      box.focus();
      // Even a selection that reaches an output region stays native while the editor has focus.
      const range = document.createRange();
      range.setStartBefore(box);
      range.setEndAfter(output);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);

      await fireEvent(box, createEvent.copy(box));

      expect(copiedTexts(calls)).toEqual([]);
      output.remove();
    });
  });
});
