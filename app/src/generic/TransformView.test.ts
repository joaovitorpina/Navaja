import { EditorView } from '@codemirror/view';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RunEnvelope } from '$bindings/RunEnvelope';
import type { ToolMeta } from '$bindings/ToolMeta';
import type { TransformSpec } from '$bindings/TransformSpec';
import { LANGUAGE_MAX_BYTES } from '../editor/size';
import { expectNoAxeViolations } from '../test/axe';
import { type Recorded, mockApp, transformTool } from '../test/fixtures';
import TransformView from './TransformView.svelte';

type Ok = Extract<RunEnvelope, { ok: unknown }>['ok'];

/** `run_tool` answers that stay pending until the test resolves them. */
function deferredRuns() {
  const pending: ((envelope: RunEnvelope) => void)[] = [];
  const answer = () => new Promise<RunEnvelope>((resolve) => pending.push(resolve));
  const resolve = (index: number, ok: Ok) => pending[index]?.({ ok });
  return { answer, resolve, count: () => pending.length };
}

const runs = (calls: Recorded[]) =>
  calls.filter((c) => c.cmd === 'run_tool' || c.cmd === 'run_tool_raw');
const runIds = (calls: Recorded[], cmd: string) =>
  calls.filter((c) => c.cmd === cmd).map((c) => c.args.runId);
const inputOf = (call: Recorded | undefined) => call?.args.input as Record<string, unknown>;

const editor = () => {
  const view = EditorView.findFromDOM(screen.getByRole('textbox', { name: 'Input' }));
  if (!view) throw new Error('no EditorView');
  return view;
};

/** Types `text` at the end of the editor, as one keystroke would. */
function type(text: string) {
  const view = editor();
  view.dispatch({
    changes: { from: view.state.doc.length, insert: text },
    userEvent: 'input.type',
  });
}

/** The fixture with `spec` changed. */
function withSpec(spec: Partial<TransformSpec>, meta: Partial<ToolMeta> = {}) {
  const ui = { ...transformTool.ui, ...spec };
  return { meta: { ...transformTool, ...meta, ui }, spec: ui };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

afterEach(() => {
  vi.useRealTimers();
});

describe('TransformView', () => {
  it('runs once after 150 ms of quiet, with the input under `input`', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ok' } } });
    render(TransformView, { meta: transformTool, spec: transformTool.ui });

    type('{');
    await vi.advanceTimersByTimeAsync(100);
    type('}');
    await vi.advanceTimersByTimeAsync(149);
    expect(runs(calls)).toHaveLength(0);

    await vi.advanceTimersByTimeAsync(1);
    expect(runs(calls)).toHaveLength(1);
    expect(runs(calls)[0]?.args.action).toBe('format');
    expect(inputOf(runs(calls)[0])).toEqual({
      indent: 2,
      sort: 'keep',
      strict: false,
      note: '',
      input: '{}',
    });
    await vi.advanceTimersByTimeAsync(1000);
    expect(runs(calls)).toHaveLength(1);
  });

  it('sends only the current mode’s options, and keeps values across modes', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ok' } } });
    render(TransformView, { meta: transformTool, spec: transformTool.ui });
    type('{}');
    await vi.waitFor(() => expect(runs(calls)).toHaveLength(1));

    await fireEvent.click(screen.getByRole('radio', { name: 'Minify' }));
    await vi.waitFor(() => expect(runs(calls)).toHaveLength(2));
    expect(runs(calls)[1]?.args.action).toBe('minify');
    expect(inputOf(runs(calls)[1])).toEqual({ strict: false, note: '', input: '{}' });
    expect(screen.queryByLabelText('Indent')).toBeNull();

    await fireEvent.click(screen.getByLabelText('Strict'));
    await vi.waitFor(() => expect(runs(calls)).toHaveLength(3));
    await fireEvent.click(screen.getByRole('radio', { name: 'Format' }));
    await vi.waitFor(() => expect(runs(calls)).toHaveLength(4));
    expect(inputOf(runs(calls)[3])).toEqual({
      indent: 2,
      sort: 'keep',
      strict: true,
      note: '',
      input: '{}',
    });
  });

  it('cancels the previous run and never lets its late result win', async () => {
    const deferred = deferredRuns();
    const calls = mockApp({ runResult: deferred.answer });
    render(TransformView, { meta: transformTool, spec: transformTool.ui });

    type('1');
    await vi.waitFor(() => expect(deferred.count()).toBe(1));
    type('2');
    await vi.waitFor(() => expect(deferred.count()).toBe(2));
    const [first, second] = runIds(calls, 'run_tool');
    expect(runIds(calls, 'cancel_run')).toEqual([first]);

    deferred.resolve(1, { result: '12', summary: 'newer' });
    expect(await screen.findByText('newer')).toBeTruthy();
    deferred.resolve(0, { result: '1', summary: 'older' });
    await settle();
    expect(screen.queryByText('older')).toBeNull();
    expect(screen.getByText('newer')).toBeTruthy();
    expect(second).not.toBe(first);
  });

  it('runs a spec that isn’t live only from Run', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ran' } } });
    const { meta, spec } = withSpec({ live: false });
    render(TransformView, { meta, spec });

    type('{}');
    await fireEvent.click(screen.getByLabelText('Strict'));
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(runs(calls)).toHaveLength(0);

    await fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(await screen.findByText('ran')).toBeTruthy();
    expect(runs(calls)).toHaveLength(1);
    expect(inputOf(runs(calls)[0])?.input).toBe('{}');
    expect(inputOf(runs(calls)[0])?.strict).toBe(true);
  });

  it('stops live runs over 1 MiB, and runs that input from the editor’s Run', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ran' } } });
    render(TransformView, { meta: transformTool, spec: transformTool.ui });
    const large = 'x'.repeat(LANGUAGE_MAX_BYTES + 1);

    editor().dispatch({ changes: { from: 0, insert: large }, userEvent: 'input.paste' });
    const run = await screen.findByRole('button', { name: 'Run' });
    type('y');
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(runs(calls)).toHaveLength(0);

    await fireEvent.click(run);
    await vi.waitFor(() => expect(runs(calls)).toHaveLength(1));
    expect(runs(calls)[0]?.cmd).toBe('run_tool_raw');
  });

  it('clears the result when the input is emptied, without running', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ran' } } });
    render(TransformView, { meta: transformTool, spec: transformTool.ui });
    type('{}');
    expect(await screen.findByText('ran')).toBeTruthy();

    const view = editor();
    view.dispatch({ changes: { from: 0, to: view.state.doc.length }, userEvent: 'delete' });
    await vi.waitFor(() => expect(screen.queryByText('ran')).toBeNull());
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(runs(calls)).toHaveLength(1);
  });

  it('waits for a valid number before a live run', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ran' } } });
    render(TransformView, { meta: transformTool, spec: transformTool.ui });
    await fireEvent.input(screen.getByLabelText('Indent'), { target: { value: '' } });

    type('{}');
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(runs(calls)).toHaveLength(0);

    await fireEvent.input(screen.getByLabelText('Indent'), { target: { value: '4' } });
    await vi.waitFor(() => expect(runs(calls)).toHaveLength(1));
    expect(inputOf(runs(calls)[0])?.indent).toBe(4);
  });

  it('shows an error in an alert in place of the last result, and axe finds nothing with every option and output', async () => {
    mockApp({
      runResult: (index) =>
        index === 0
          ? { ok: { result: '{\n  "a": 1\n}', summary: 'One key' } }
          : { err: { code: 'core.invalid_input', message: 'Not JSON.', details: null } },
    });
    render(TransformView, { meta: transformTool, spec: transformTool.ui });
    for (const label of ['Indent', 'Key order', 'Strict', 'Note']) {
      expect(screen.getByLabelText(label)).toBeTruthy();
    }

    type('{"a": 1}');
    expect(await screen.findByText('One key')).toBeTruthy();
    await expectNoAxeViolations();

    type('x');
    expect((await screen.findByRole('alert')).textContent).toBe('Not JSON.');
    expect(screen.queryByText('One key')).toBeNull();
    await expectNoAxeViolations();
  });

  /** The fixture with Format destructive. */
  const destructiveFormat = (live: boolean) =>
    withSpec(
      { live, modes: ['format', 'minify'] },
      {
        actions: [
          { id: 'format', label: 'Format', destructive: true },
          { id: 'minify', label: 'Minify', destructive: false },
        ],
      },
    );

  it('asks before a destructive mode runs: Cancel and Esc run nothing, Confirm runs once', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ran' } } });
    const { meta, spec } = destructiveFormat(false);
    render(TransformView, { meta, spec });
    type('{}');
    const run = screen.getByRole<HTMLButtonElement>('button', { name: 'Run' });
    expect(run.disabled).toBe(false);

    run.focus();
    await fireEvent.click(run);
    const dialog = await screen.findByRole('alertdialog', { name: 'Run this action?' });
    expect(dialog.textContent).toContain('outside Navaja');
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Cancel' })),
    );
    await expectNoAxeViolations();
    await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await vi.waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    await vi.waitFor(() => expect(document.activeElement).toBe(run));

    await fireEvent.click(run);
    await screen.findByRole('alertdialog');
    await fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await vi.waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    await settle();
    expect(runs(calls)).toHaveLength(0);

    await fireEvent.click(run);
    // The confirm button names the mode it runs.
    await fireEvent.click(await screen.findByRole('button', { name: 'Format' }));
    expect(await screen.findByText('ran')).toBeTruthy();
    expect(runs(calls)).toHaveLength(1);
    expect(inputOf(runs(calls)[0])?.input).toBe('{}');
    expect(runs(calls)[0]?.args.action).toBe('format');
    await vi.waitFor(() => expect(document.activeElement).toBe(run));
  });

  it('never runs a destructive mode live, even in a live spec', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ran' } } });
    const { meta, spec } = destructiveFormat(true);
    render(TransformView, { meta, spec });
    type('{}');
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(runs(calls)).toHaveLength(0);
    // Run stands in for the live run, and asks.
    await fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(await screen.findByRole('alertdialog')).toBeTruthy();
    expect(runs(calls)).toHaveLength(0);
  });

  it('asks before the editor’s Run starts a destructive mode over 1 MiB', async () => {
    const calls = mockApp({ runResult: { ok: { result: '{}', summary: 'ran' } } });
    const { meta, spec } = destructiveFormat(false);
    render(TransformView, { meta, spec });
    const large = 'x'.repeat(LANGUAGE_MAX_BYTES + 1);
    editor().dispatch({ changes: { from: 0, insert: large }, userEvent: 'input.paste' });
    // The editor's Run, which replaces the one under the editor.
    await screen.findByText(/Large text/);
    const run = screen.getByRole('button', { name: 'Run' });

    await fireEvent.click(run);
    await fireEvent.click(await screen.findByRole('button', { name: 'Format' }));
    await vi.waitFor(() => expect(runs(calls)).toHaveLength(1));
    expect(runs(calls)[0]?.cmd).toBe('run_tool_raw');
    await vi.waitFor(() => expect(document.activeElement).toBe(run));
  });

  it('cancels a pending run when the view goes away', async () => {
    const deferred = deferredRuns();
    const calls = mockApp({ runResult: deferred.answer });
    const { unmount } = render(TransformView, { meta: transformTool, spec: transformTool.ui });
    type('{}');
    await vi.waitFor(() => expect(deferred.count()).toBe(1));

    unmount();

    await vi.waitFor(() => expect(runIds(calls, 'cancel_run')).toEqual(runIds(calls, 'run_tool')));
  });
});
