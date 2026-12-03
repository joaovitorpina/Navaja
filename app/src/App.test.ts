import { EditorView } from '@codemirror/view';
import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import type { ToolMeta } from '$bindings/ToolMeta';
import App from './App.svelte';
import { router } from './lib/router.svelte';
import { expectNoAxeViolations } from './test/axe';
import { catalog, envelopeBytes, mockApp, transformTool, uuidTool } from './test/fixtures';

const countError = {
  err: {
    code: 'uuid.count_out_of_range',
    message: 'Choose between 1 and 10,000 UUIDs.',
    details: null,
  },
};

describe('shell', () => {
  it('builds navigation from list_tools and reports ready after the first frame', async () => {
    let navShown: boolean | undefined;
    const calls = mockApp({
      commands: {
        shell_ready: () => {
          navShown = screen.queryByRole('navigation', { name: 'Tools' }) !== null;
          return null;
        },
      },
    });
    render(App);

    const nav = await screen.findByRole('navigation', { name: 'Tools' });
    expect(within(nav).getByRole('heading', { name: 'Encoders' })).toBeTruthy();
    expect(within(nav).getByRole('heading', { name: 'Generators' })).toBeTruthy();
    expect(within(nav).getByRole('link', { name: 'UUID generator' })).toBeTruthy();
    await vi.waitFor(() => expect(calls.map((c) => c.cmd)).toContain('shell_ready'));
    expect(navShown).toBe(true);
    // Not elevated: no banner.
    expect(screen.queryByRole('status')).toBeNull();
  });

  it("sends the tray menu's text with shell_ready", async () => {
    const pinned = { ...catalog.tools[0], id: 'pinned', name: 'Pinned tool', tray: true };
    const calls = mockApp({
      commands: { list_tools: () => ({ ...catalog, tools: [...catalog.tools, pinned] }) },
    });
    render(App);

    await vi.waitFor(() => expect(calls.map((c) => c.cmd)).toContain('shell_ready'));
    expect(calls.find((c) => c.cmd === 'shell_ready')?.args).toEqual({
      labels: {
        'shell.tray.open': 'Open Navaja',
        'shell.tray.search': 'Search tools…',
        'shell.tray.quit': 'Quit Navaja',
        'tool.pinned.name': 'Pinned tool',
      },
    });
  });

  it('shows the start failure before reporting ready', async () => {
    let alertShown: boolean | undefined;
    const calls = mockApp({
      commands: {
        list_tools: () => {
          throw new Error('registry unavailable');
        },
        shell_ready: () => {
          alertShown = screen.queryByRole('alert') !== null;
          return null;
        },
      },
    });
    render(App);

    expect((await screen.findByRole('alert')).textContent).toContain(
      'Navaja could not load its tools.',
    );
    await vi.waitFor(() => expect(calls.map((c) => c.cmd)).toContain('shell_ready'));
    expect(alertShown).toBe(true);
    // No catalog, so only the tray's fixed items get text.
    expect(Object.keys(calls.find((c) => c.cmd === 'shell_ready')?.args.labels ?? {})).toEqual([
      'shell.tray.open',
      'shell.tray.search',
      'shell.tray.quit',
    ]);
  });

  it('runs a generator on open and shows its output', async () => {
    const calls = mockApp({ runResult: { ok: { uuids: '0190e2b4-aaaa-7bbb-8ccc-ddddeeeeffff' } } });
    router.go({ kind: 'tool', id: 'uuid' });
    render(App);

    expect(await screen.findByRole('heading', { name: 'UUID generator', level: 1 })).toBeTruthy();
    expect(await screen.findByText('0190e2b4-aaaa-7bbb-8ccc-ddddeeeeffff')).toBeTruthy();

    const run = calls.find((c) => c.cmd === 'run_tool');
    expect(run?.args).toMatchObject({
      tool: 'uuid',
      action: 'generate',
      input: { version: 'v4', count: 1, uppercase: false },
    });
  });

  it('sends changed options and shows the error of the run the user started', async () => {
    // The run on open succeeds, so the alert can only come from the click.
    const calls = mockApp({ runResult: (i) => (i === 0 ? { ok: { uuids: 'A' } } : countError) });
    router.go({ kind: 'tool', id: 'uuid' });
    render(App);

    expect(await screen.findByText('A')).toBeTruthy();
    expect(screen.queryByRole('alert')).toBeNull();

    await fireEvent.change(screen.getByLabelText('Version'), { target: { value: 'v7' } });
    await fireEvent.click(screen.getByRole('button', { name: 'Generate' }));

    expect(await screen.findByRole('alert')).toHaveProperty(
      'textContent',
      'Choose between 1 and 10,000 UUIDs.',
    );
    const runs = calls.filter((c) => c.cmd === 'run_tool');
    expect(runs).toHaveLength(2);
    expect(runs[1]?.args).toMatchObject({ input: { version: 'v7' } });
  });

  it('replaces the output with the result of the run the user started', async () => {
    mockApp({ runResult: (i) => ({ ok: { uuids: i === 0 ? 'A' : 'B' } }) });
    router.go({ kind: 'tool', id: 'uuid' });
    render(App);

    expect(await screen.findByText('A')).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Generate' }));

    expect(await screen.findByText('B')).toBeTruthy();
    expect(screen.queryByText('A')).toBeNull();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('does not generate while How many is blank or not a number', async () => {
    const calls = mockApp({ runResult: { ok: { uuids: 'A' } } });
    router.go({ kind: 'tool', id: 'uuid' });
    render(App);
    await screen.findByText('A');

    const count = screen.getByLabelText<HTMLInputElement>('How many');
    for (const typed of ['', 'abc']) {
      await fireEvent.input(count, { target: { value: typed } });
      expect(count.validity.valid).toBe(false);
      await fireEvent.click(screen.getByRole('button', { name: 'Generate' }));
    }
    expect(calls.filter((c) => c.cmd === 'run_tool')).toHaveLength(1);

    await fireEvent.input(count, { target: { value: '3' } });
    await fireEvent.click(screen.getByRole('button', { name: 'Generate' }));
    await vi.waitFor(() => expect(calls.filter((c) => c.cmd === 'run_tool')).toHaveLength(2));
    expect(calls.filter((c) => c.cmd === 'run_tool')[1]?.args).toMatchObject({
      input: { count: 3 },
    });
  });

  it('copies output through copy_text', async () => {
    const calls = mockApp({ runResult: { ok: { uuids: 'X' } } });
    router.go({ kind: 'tool', id: 'uuid' });
    render(App);
    await screen.findByText('X');

    await fireEvent.click(screen.getByRole('button', { name: 'Copy' }));

    expect(await screen.findByRole('button', { name: 'Copied' })).toBeTruthy();
    expect(calls.filter((c) => c.cmd === 'copy_text').map((c) => c.args)).toEqual([{ text: 'X' }]);
  });

  it('says so when a copy fails', async () => {
    mockApp({
      runResult: { ok: { uuids: 'X' } },
      commands: {
        copy_text: () => {
          throw new Error('clipboard unavailable');
        },
      },
    });
    router.go({ kind: 'tool', id: 'uuid' });
    render(App);
    await screen.findByText('X');

    await fireEvent.click(screen.getByRole('button', { name: 'Copy' }));

    expect(await screen.findByRole('button', { name: 'Copy failed' })).toBeTruthy();
  });

  it('filters the sidebar through Rust search', async () => {
    const calls = mockApp({ search: (q) => (q === 'uid' ? [{ id: 'uuid', score: 23 }] : []) });
    router.go({ kind: 'home' });
    render(App);

    const filter = await screen.findByRole('searchbox', { name: 'Filter tools' });
    await fireEvent.input(filter, { target: { value: 'uid' } });

    const results = await screen.findByRole('list', { name: 'Matching tools' });
    expect(
      within(results)
        .getAllByRole('link')
        .map((a) => a.textContent?.trim()),
    ).toEqual(['UUID generator']);
    expect(calls.some((c) => c.cmd === 'search' && c.args.query === 'uid')).toBe(true);
  });

  it('warns when running elevated', async () => {
    mockApp({ elevated: true });
    render(App);
    expect(await screen.findByRole('status')).toHaveProperty(
      'textContent',
      expect.stringContaining('running with administrator or root rights'),
    );
  });

  it('opens the palette when the tray asks', async () => {
    mockApp({});
    render(App);
    await screen.findByRole('navigation', { name: 'Tools' });
    window.dispatchEvent(new Event('navaja:palette'));
    expect(await screen.findByRole('dialog')).toBeTruthy();
  });

  it('exposes the highlighted palette result to assistive technology', async () => {
    mockApp({
      search: () => [
        { id: 'other', score: 0 },
        { id: 'uuid', score: 0 },
      ],
    });
    router.go({ kind: 'home' });
    render(App);

    await fireEvent.click(await screen.findByRole('button', { name: 'Search all tools' }));
    const input = await screen.findByRole('combobox');
    const options = await screen.findAllByRole('option');
    expect(options.map((o) => o.textContent?.trim())).toEqual([
      expect.stringContaining('Other encoder'),
      expect.stringContaining('UUID generator'),
    ]);

    await vi.waitFor(() =>
      expect(input.getAttribute('aria-activedescendant')).toBe(options[0]?.id),
    );
    const controls = input.getAttribute('aria-controls');
    expect(controls).toBeTruthy();
    expect(document.getElementById(controls ?? '')?.contains(options[0] ?? null)).toBe(true);
  });

  it('puts the theme back when saving it fails', async () => {
    const calls = mockApp({
      commands: {
        settings_set: () => {
          throw new Error('settings file is read-only');
        },
      },
    });
    router.go({ kind: 'settings' });
    render(App);

    const theme = await screen.findByLabelText<HTMLSelectElement>('Theme');
    expect(theme.value).toBe('system');
    await fireEvent.change(theme, { target: { value: 'dark' } });

    expect((await screen.findByRole('alert')).textContent).toContain('settings file is read-only');
    expect(theme.value).toBe('system');
    expect(document.documentElement.hasAttribute('data-theme')).toBe(false);
    expect(calls.find((c) => c.cmd === 'settings_set')?.args).toEqual({
      settings: { version: 1, theme: 'dark' },
    });
  });

  it('shows an unknown tool as not found', async () => {
    mockApp({});
    router.go({ kind: 'tool', id: 'nope' });
    render(App);
    expect(await screen.findByText('No such tool.')).toBeTruthy();
  });
});

const fails = (message: string) => () => {
  throw new Error(message);
};

const commandsCalled = (calls: { cmd: string }[], ...names: string[]) =>
  calls.filter((c) => names.includes(c.cmd)).map((c) => c.cmd);

describe('repository link, logs and quit', () => {
  it('opens the repository from About through open_url', async () => {
    const calls = mockApp({});
    router.go({ kind: 'about' });
    render(App);

    const repository = await screen.findByRole('button', {
      name: 'github.com/joaovitorpina/Navaja',
    });
    // A button, not a link: the page holds no external href to follow.
    expect(document.querySelector('a[href*="://"]')).toBeNull();
    await fireEvent.click(repository);

    await vi.waitFor(() =>
      expect(calls.filter((c) => c.cmd === 'open_url').map((c) => c.args)).toEqual([
        { url: 'https://github.com/joaovitorpina/Navaja' },
      ]),
    );
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('says so, without the URL, when the browser cannot be opened', async () => {
    mockApp({ commands: { open_url: fails('Could not open the web browser.') } });
    router.go({ kind: 'about' });
    render(App);

    await fireEvent.click(
      await screen.findByRole('button', { name: 'github.com/joaovitorpina/Navaja' }),
    );

    const alert = await screen.findByRole('alert');
    expect(alert.textContent?.trim()).toBe('Navaja could not open your web browser.');
  });

  it('opens the logs folder from Settings', async () => {
    const calls = mockApp({});
    router.go({ kind: 'settings' });
    render(App);

    expect(await screen.findByText(/seven daily log files/)).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Open logs folder' }));

    await vi.waitFor(() => expect(commandsCalled(calls, 'open_logs')).toEqual(['open_logs']));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('says so when the logs folder cannot be opened', async () => {
    mockApp({ commands: { open_logs: fails('Could not open the file manager.') } });
    router.go({ kind: 'settings' });
    render(App);

    await fireEvent.click(await screen.findByRole('button', { name: 'Open logs folder' }));

    const alert = await screen.findByRole('alert');
    expect(alert.textContent?.trim()).toBe('Navaja could not open its logs folder.');
  });

  it('offers the logs folder and quitting when the tools could not be loaded', async () => {
    const calls = mockApp({ commands: { list_tools: fails('registry unavailable') } });
    render(App);

    await fireEvent.click(await screen.findByRole('button', { name: 'Open logs folder' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Quit Navaja' }));

    await vi.waitFor(() =>
      expect(commandsCalled(calls, 'open_logs', 'quit')).toEqual(['open_logs', 'quit']),
    );
    // Only the start failure itself is reported.
    expect(screen.getAllByRole('alert')).toHaveLength(1);
  });

  it('says so when the failure view cannot open the logs or quit', async () => {
    mockApp({
      commands: {
        list_tools: fails('registry unavailable'),
        open_logs: fails('Could not open the file manager.'),
        quit: fails('ipc unavailable'),
      },
    });
    render(App);

    await fireEvent.click(await screen.findByRole('button', { name: 'Open logs folder' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Quit Navaja' }));

    expect(await screen.findByText('Navaja could not open its logs folder.')).toBeTruthy();
    expect(await screen.findByText('Navaja could not quit.')).toBeTruthy();
    expect(screen.getAllByRole('alert')).toHaveLength(3);
  });

  /**
   * Fails twice through `button` and checks that the second failure shows a
   * new alert node, which a screen reader announces again, in place of the first.
   */
  async function expectNewAlertOnRetry(button: HTMLElement, text: string) {
    await fireEvent.click(button);
    const first = await screen.findByText(text);
    expect(first.getAttribute('role')).toBe('alert');

    await fireEvent.click(button);
    await vi.waitFor(() => expect(screen.getByText(text)).not.toBe(first));
    const second = screen.getByText(text);
    expect(second.getAttribute('role')).toBe('alert');
    expect(first.isConnected).toBe(false);
    expect(screen.getAllByText(text)).toHaveLength(1);
  }

  it('shows a new alert when the browser fails to open again', async () => {
    const calls = mockApp({ commands: { open_url: fails('Could not open the web browser.') } });
    router.go({ kind: 'about' });
    render(App);

    await expectNewAlertOnRetry(
      await screen.findByRole('button', { name: 'github.com/joaovitorpina/Navaja' }),
      'Navaja could not open your web browser.',
    );
    expect(commandsCalled(calls, 'open_url')).toEqual(['open_url', 'open_url']);
  });

  it('shows a new alert when the logs folder fails to open again', async () => {
    const calls = mockApp({ commands: { open_logs: fails('Could not open the file manager.') } });
    router.go({ kind: 'settings' });
    render(App);

    await expectNewAlertOnRetry(
      await screen.findByRole('button', { name: 'Open logs folder' }),
      'Navaja could not open its logs folder.',
    );
    expect(commandsCalled(calls, 'open_logs')).toEqual(['open_logs', 'open_logs']);
  });

  it('shows a new alert when quitting fails again', async () => {
    const calls = mockApp({
      commands: { list_tools: fails('registry unavailable'), quit: fails('ipc unavailable') },
    });
    render(App);

    await expectNewAlertOnRetry(
      await screen.findByRole('button', { name: 'Quit Navaja' }),
      'Navaja could not quit.',
    );
    expect(commandsCalled(calls, 'quit')).toEqual(['quit', 'quit']);
  });
});

describe('panes (F6)', () => {
  const f6 = (shiftKey = false) =>
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'F6', code: 'F6', shiftKey });

  // jsdom loads no CSS, so the focus ring itself (app.css) is checked on the
  // running app; here, focus has to land on an element that can show it.
  function focused(): HTMLElement {
    const active = document.activeElement as HTMLElement;
    expect(active).not.toBe(document.body);
    return active;
  }

  async function openTransform() {
    mockApp({
      commands: { list_tools: () => ({ ...catalog, tools: [...catalog.tools, transformTool] }) },
    });
    router.go({ kind: 'tool', id: 'fmt' });
    render(App);
    await screen.findByRole('radio', { name: 'Format' });
    return {
      nav: screen.getByRole('navigation', { name: 'Tools' }),
      editor: screen.getByRole('textbox', { name: 'Input' }),
      output: screen.getByRole('group', { name: 'Output' }),
    };
  }

  it('moves from the sidebar to main, the input and the output, then wraps', async () => {
    const { nav, editor, output } = await openTransform();

    await f6();
    expect(nav.contains(focused())).toBe(true);
    await f6();
    expect(focused()).toBe(screen.getByRole('radio', { name: 'Format' }));
    await f6();
    expect(focused()).toBe(editor);
    // Nothing to focus in the output yet, so the pane itself takes focus.
    await f6();
    expect(focused()).toBe(output);
    expect(output.getAttribute('tabindex')).toBe('-1');
    await f6();
    expect(nav.contains(focused())).toBe(true);
    // Focusable only while it holds focus: a click there won't focus it.
    expect(output.hasAttribute('tabindex')).toBe(false);
  });

  it('goes backwards with Shift+F6 and wraps from the first pane to the last', async () => {
    const { nav, editor, output } = await openTransform();

    screen.getByRole('link', { name: 'Navaja' }).focus();
    await f6(true);
    expect(focused()).toBe(output);
    await f6(true);
    expect(focused()).toBe(editor);
    await f6(true);
    expect(focused()).toBe(screen.getByRole('radio', { name: 'Format' }));
    await f6(true);
    expect(nav.contains(focused())).toBe(true);
  });

  it('leaves the CodeMirror input instead of being kept by it', async () => {
    const { editor, output } = await openTransform();
    const view = EditorView.findFromDOM(editor);

    editor.focus();
    const kept = await fireEvent.keyDown(editor, { key: 'F6', code: 'F6' });
    expect(kept).toBe(false); // default prevented
    expect(focused()).toBe(output);
    expect(view?.state.doc.toString()).toBe('');

    await f6(true);
    expect(focused()).toBe(editor);
  });

  it('goes back to where focus was in a pane', async () => {
    const { editor } = await openTransform();

    const strict = screen.getByRole('checkbox', { name: 'Strict' });
    strict.focus();
    await f6();
    expect(focused()).toBe(editor);
    await f6(true);
    expect(focused()).toBe(strict);
  });

  it('cycles the sidebar and main on a page without a tool', async () => {
    mockApp({});
    router.go({ kind: 'about' });
    render(App);
    const nav = await screen.findByRole('navigation', { name: 'Tools' });
    const main = screen.getByRole('main');

    await f6();
    expect(nav.contains(focused())).toBe(true);
    await f6();
    expect(main.contains(focused())).toBe(true);
    await f6();
    expect(nav.contains(focused())).toBe(true);
  });

  it('does nothing while the palette is open, or with Ctrl', async () => {
    mockApp({});
    router.go({ kind: 'home' });
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Search all tools' }));
    const dialog = await screen.findByRole('dialog');
    await vi.waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    const before = document.activeElement;
    await f6();
    expect(document.activeElement).toBe(before);

    await fireEvent.keyDown(before ?? document.body, { key: 'Escape' });
    await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    const filter = screen.getByRole('searchbox', { name: 'Filter tools' });
    filter.focus();
    await fireEvent.keyDown(filter, { key: 'F6', code: 'F6', ctrlKey: true });
    expect(document.activeElement).toBe(filter);
  });
});

describe('axe', () => {
  /** The catalog plus one tool whose UiSpec is `ui`. */
  const withTool = (ui: ToolMeta['ui']) => ({
    list_tools: () => ({
      ...catalog,
      tools: [...catalog.tools, { ...uuidTool, id: 'extra', name: 'Extra tool', ui }],
    }),
  });

  it('finds nothing on Home', async () => {
    mockApp({});
    router.go({ kind: 'home' });
    render(App);
    await screen.findByRole('heading', { name: 'Navaja', level: 1 });
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing on Settings', async () => {
    mockApp({});
    router.go({ kind: 'settings' });
    render(App);
    await screen.findByLabelText('Theme');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing on About', async () => {
    mockApp({});
    router.go({ kind: 'about' });
    render(App);
    await screen.findByText('Version 0.0.0');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing on a generator, its output and an error', async () => {
    mockApp({ runResult: (i) => (i === 0 ? { ok: { uuids: 'A' } } : countError) });
    router.go({ kind: 'tool', id: 'uuid' });
    render(App);
    await screen.findByText('A');
    await expectNoAxeViolations(document.body, { page: true });

    await fireEvent.click(screen.getByRole('button', { name: 'Generate' }));
    await screen.findByRole('alert');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing on a transform, its outputs and an error', async () => {
    mockApp({
      commands: {
        list_tools: () => ({ ...catalog, tools: [...catalog.tools, transformTool] }),
        run_tool: () => envelopeBytes(countError),
      },
    });
    router.go({ kind: 'tool', id: 'fmt' });
    render(App);
    await screen.findByRole('radio', { name: 'Format' });
    await expectNoAxeViolations(document.body, { page: true });

    const box = screen.getByRole('textbox', { name: 'Input' });
    EditorView.findFromDOM(box)?.dispatch({ changes: { from: 0, insert: '{}' } });
    await screen.findByRole('alert', {}, { timeout: 2000 });
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing in the open palette', async () => {
    mockApp({ search: () => [{ id: 'uuid', score: 0 }] });
    router.go({ kind: 'home' });
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Search all tools' }));
    await screen.findByRole('option');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing in the filtered sidebar', async () => {
    mockApp({ search: () => [{ id: 'uuid', score: 0 }] });
    router.go({ kind: 'home' });
    render(App);
    const filter = await screen.findByRole('searchbox', { name: 'Filter tools' });
    await fireEvent.input(filter, { target: { value: 'uid' } });
    await screen.findByRole('list', { name: 'Matching tools' });
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing in the elevated banner', async () => {
    mockApp({ elevated: true });
    router.go({ kind: 'home' });
    render(App);
    await screen.findByRole('status');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing on the start failure', async () => {
    mockApp({ commands: { list_tools: fails('registry unavailable') } });
    render(App);
    await screen.findByRole('alert');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing for an unknown tool', async () => {
    mockApp({});
    router.go({ kind: 'tool', id: 'nope' });
    render(App);
    await screen.findByText('No such tool.');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing when a custom view is missing from the build', async () => {
    mockApp({ commands: withTool({ kind: 'custom', view: 'extra' }) });
    router.go({ kind: 'tool', id: 'extra' });
    render(App);
    await screen.findByText('This tool’s view is missing from this build.');
    await expectNoAxeViolations(document.body, { page: true });
  });

  it('finds nothing for a view this version does not support', async () => {
    mockApp({ commands: withTool({ kind: 'unsupported' }) });
    router.go({ kind: 'tool', id: 'extra' });
    render(App);
    await screen.findByText('This tool needs a newer version of Navaja.');
    await expectNoAxeViolations(document.body, { page: true });
  });
});
