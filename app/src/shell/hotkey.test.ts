import { describe, expect, it } from 'vitest';
import { KEYS, label, record } from './hotkey';

const key = (init: KeyboardEventInit) => record(new KeyboardEvent('keydown', init));

describe('global shortcut recording', () => {
  it('spells modifiers in a fixed order, then the key by its position', () => {
    expect(key({ key: 'n', code: 'KeyN', ctrlKey: true, shiftKey: true })).toEqual({
      kind: 'combination',
      value: 'Control+Shift+KeyN',
    });
    expect(
      key({ key: 'F12', code: 'F12', metaKey: true, shiftKey: true, altKey: true, ctrlKey: true }),
    ).toEqual({ kind: 'combination', value: 'Control+Alt+Shift+Super+F12' });
    // AZERTY: the letter typed is "a", the position is Q's.
    expect(key({ key: 'a', code: 'KeyQ', altKey: true })).toEqual({
      kind: 'combination',
      value: 'Alt+KeyQ',
    });
  });

  it('waits while only modifiers are down', () => {
    expect(key({ key: 'Control', code: 'ControlLeft', ctrlKey: true })).toEqual({
      kind: 'modifier',
    });
    expect(key({ key: 'Shift', code: 'ShiftRight', shiftKey: true })).toEqual({
      kind: 'modifier',
    });
    expect(key({ key: 'Meta', code: 'MetaLeft', metaKey: true })).toEqual({ kind: 'modifier' });
  });

  it('needs Ctrl, Alt or Super', () => {
    expect(key({ key: 'n', code: 'KeyN' })).toEqual({ kind: 'needs-modifier' });
    expect(key({ key: 'N', code: 'KeyN', shiftKey: true })).toEqual({ kind: 'needs-modifier' });
  });

  it('cancels on Escape and Tab, and refuses keys it cannot register', () => {
    expect(key({ key: 'Escape', code: 'Escape', ctrlKey: true })).toEqual({ kind: 'cancel' });
    expect(key({ key: 'Tab', code: 'Tab' })).toEqual({ kind: 'cancel' });
    expect(key({ key: "'", code: 'Quote', ctrlKey: true })).toEqual({ kind: 'unsupported' });
    expect(key({ key: 'F13', code: 'F13', ctrlKey: true })).toEqual({ kind: 'unsupported' });
  });

  it('keeps the same keys as Rust', () => {
    // src/hotkey.rs checks the same count.
    expect(KEYS).toHaveLength(71);
    expect(KEYS).not.toContain('Quote');
  });

  it('labels a combination for people', () => {
    expect(label('Control+Shift+KeyN')).toBe('Ctrl+Shift+N');
    expect(label('Alt+Digit5')).toBe('Alt+5');
    expect(label('Control+ArrowUp')).toBe('Ctrl+↑');
    expect(label('Control+Super+Slash')).toMatch(/^Ctrl\+(Super|Win)\+\/$/);
  });
});
