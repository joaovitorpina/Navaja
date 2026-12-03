import { fireEvent, render, screen } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { router } from '../lib/router.svelte';
import { mockApp } from '../test/fixtures';

function openSettings(options: Parameters<typeof mockApp>[0] = {}) {
  const calls = mockApp(options);
  router.go({ kind: 'settings' });
  render(App);
  return calls;
}

const saved = (calls: ReturnType<typeof mockApp>) =>
  calls.filter((c) => c.cmd === 'settings_set').map((c) => c.args.settings);

describe('global shortcut recorder', () => {
  it('records a combination from the keyboard and saves it', async () => {
    const calls = openSettings();
    const record = await screen.findByRole('button', { name: 'Record a shortcut' });
    expect(screen.getByText('No shortcut set.')).toBeTruthy();

    await fireEvent.click(record);
    expect(record.textContent).toContain('Press the keys');
    // Modifiers alone keep it listening.
    await fireEvent.keyDown(record, { key: 'Control', code: 'ControlLeft', ctrlKey: true });
    await fireEvent.keyDown(record, {
      key: 'Shift',
      code: 'ShiftLeft',
      ctrlKey: true,
      shiftKey: true,
    });
    expect(saved(calls)).toEqual([]);
    await fireEvent.keyDown(record, { key: 'N', code: 'KeyN', ctrlKey: true, shiftKey: true });

    await vi.waitFor(() =>
      expect(saved(calls)).toEqual([
        { version: 1, theme: 'system', shortcut: 'Control+Shift+KeyN' },
      ]),
    );
    expect((await screen.findByText(/Shift\+N$/)).tagName).toBe('KBD');
    expect(screen.getByRole('button', { name: 'Change shortcut' })).toBeTruthy();
  });

  it('clears the saved combination', async () => {
    const calls = openSettings({
      commands: {
        settings_get: () => ({ version: 1, theme: 'system', shortcut: 'Alt+KeyJ' }),
      },
    });
    expect((await screen.findByText('Alt+J')).tagName).toBe('KBD');
    await fireEvent.click(screen.getByRole('button', { name: 'Clear' }));

    await vi.waitFor(() =>
      expect(saved(calls)).toEqual([{ version: 1, theme: 'system', shortcut: null }]),
    );
    expect(await screen.findByText('No shortcut set.')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Clear' })).toBeNull();
  });

  it('asks for a modifier, and Escape stops without saving', async () => {
    const calls = openSettings();
    const record = await screen.findByRole('button', { name: 'Record a shortcut' });
    await fireEvent.click(record);
    await fireEvent.keyDown(record, { key: 'n', code: 'KeyN' });
    expect((await screen.findByRole('status')).textContent).toContain('Include Ctrl, Alt');
    expect(record.textContent).toContain('Press the keys');

    await fireEvent.keyDown(record, { key: 'Escape', code: 'Escape' });
    expect(record.textContent).toContain('Record a shortcut');
    // Not listening any more: keys do nothing.
    await fireEvent.keyDown(record, { key: 'K', code: 'KeyK', ctrlKey: true });
    expect(saved(calls)).toEqual([]);
  });

  it("does not open the palette with the recorder's keys", async () => {
    openSettings();
    const record = await screen.findByRole('button', { name: 'Record a shortcut' });
    await fireEvent.click(record);
    await fireEvent.keyDown(record, { key: 'k', code: 'KeyK', ctrlKey: true, metaKey: true });
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('keeps the old combination when the system refuses the new one', async () => {
    const calls = openSettings({
      commands: {
        settings_get: () => ({ version: 1, theme: 'system', shortcut: 'Alt+KeyJ' }),
        settings_set: () => {
          throw new Error('The system would not give Navaja that combination.');
        },
      },
    });
    const change = await screen.findByRole('button', { name: 'Change shortcut' });
    await fireEvent.click(change);
    await fireEvent.keyDown(change, { key: 'p', code: 'KeyP', ctrlKey: true });

    expect((await screen.findByRole('alert')).textContent).toContain('would not give Navaja');
    expect(saved(calls)).toEqual([{ version: 1, theme: 'system', shortcut: 'Control+KeyP' }]);
    expect(screen.getByText('Alt+J').tagName).toBe('KBD');
  });

  it('explains the Wayland way instead of recording', async () => {
    openSettings({ globalShortcut: false });
    expect(await screen.findByText('navaja --toggle')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Record a shortcut' })).toBeNull();
  });
});
