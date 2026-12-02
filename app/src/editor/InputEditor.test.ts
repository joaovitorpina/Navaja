import { insertNewline, selectAll } from '@codemirror/commands';
import { language } from '@codemirror/language';
import { jsonLanguage } from '@codemirror/lang-json';
import { EditorView } from '@codemirror/view';
import { createEvent, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { routeOutputCopies } from '$lib/copy';
import { expectNoAxeViolations } from '../test/axe';
import { mockApp } from '../test/fixtures';
import InputEditor from './InputEditor.svelte';
import { EDITOR_MAX_BYTES, LANGUAGE_MAX_BYTES } from './size';

const MIB = 2 ** 20;
/** Text of `bytes` UTF-8 bytes, on lines of 64 characters. */
const textOf = (bytes: number) =>
  ('x'.repeat(63) + '\n').repeat(Math.floor(bytes / 64)) + 'y'.repeat(bytes % 64);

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
