import { describe, expect, it } from 'vitest';
import { isMac, isPaletteShortcut, paneStep } from './keys';

const press = (init: KeyboardEventInit) =>
  isPaletteShortcut(
    new KeyboardEvent('keydown', { ...init, [isMac() ? 'metaKey' : 'ctrlKey']: true }),
  );

describe('palette shortcut', () => {
  it('matches the letter K with the platform modifier', () => {
    expect(press({ key: 'k', code: 'KeyK' })).toBe(true);
    expect(press({ key: 'K', code: 'KeyK' })).toBe(true);
    expect(isPaletteShortcut(new KeyboardEvent('keydown', { key: 'k', code: 'KeyK' }))).toBe(false);
    expect(press({ key: 'k', code: 'KeyK', shiftKey: true })).toBe(false);
    expect(press({ key: 'k', code: 'KeyK', altKey: true })).toBe(false);
  });

  it('falls back to the K position on non-Latin layouts', () => {
    expect(press({ key: 'л', code: 'KeyK' })).toBe(true);
    expect(press({ key: 'κ', code: 'KeyK' })).toBe(true);
  });

  it('follows the letter, not the position, on Latin layouts', () => {
    // Dvorak: the K position types "t", and K sits where QWERTY has V.
    expect(press({ key: 't', code: 'KeyK' })).toBe(false);
    expect(press({ key: 'k', code: 'KeyV' })).toBe(true);
  });
});

describe('pane keys', () => {
  const step = (init: KeyboardEventInit) => paneStep(new KeyboardEvent('keydown', init));

  it('moves forward on F6 and back on Shift+F6', () => {
    expect(step({ key: 'F6', code: 'F6' })).toBe(1);
    expect(step({ key: 'F6', code: 'F6', shiftKey: true })).toBe(-1);
  });

  it('knows F6 by its code when WebKitGTK sends no key name', () => {
    expect(step({ key: 'Unidentified', code: 'F6', shiftKey: true })).toBe(-1);
  });

  it('leaves other keys and modified F6 alone', () => {
    expect(step({ key: 'F5', code: 'F5' })).toBe(0);
    expect(step({ key: 'Tab', code: 'Tab' })).toBe(0);
    expect(step({ key: 'F6', code: 'F6', ctrlKey: true })).toBe(0);
    expect(step({ key: 'F6', code: 'F6', altKey: true })).toBe(0);
    expect(step({ key: 'F6', code: 'F6', metaKey: true })).toBe(0);
  });
});
