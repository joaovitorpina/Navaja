// The global shortcut's combination, as Settings records it and Rust's
// src/hotkey.rs reads it: modifiers in the order Control, Alt, Shift, Super,
// then one key by its KeyboardEvent.code, joined by "+" ("Control+Shift+KeyN").
// Keys are physical positions, as the OS registers them, not layout letters.
import { isMac } from './keys';

/** The keys a combination may end with. src/hotkey.rs keeps the same list. */
export const KEYS: readonly string[] = [
  ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split('').map((letter) => `Key${letter}`),
  ...'0123456789'.split('').map((digit) => `Digit${digit}`),
  ...Array.from({ length: 12 }, (_, i) => `F${i + 1}`),
  'Space',
  'Enter',
  'Backspace',
  'Delete',
  'Insert',
  'Home',
  'End',
  'PageUp',
  'PageDown',
  'ArrowUp',
  'ArrowDown',
  'ArrowLeft',
  'ArrowRight',
  'Minus',
  'Equal',
  'BracketLeft',
  'BracketRight',
  'Backslash',
  'Semicolon',
  'Backquote',
  'Comma',
  'Period',
  'Slash',
];

const MODIFIER_KEYS = new Set(['Control', 'Alt', 'AltGraph', 'Shift', 'Meta', 'OS', 'Super']);

/** What one keydown means while the recorder listens. */
export type Recorded =
  | { kind: 'combination'; value: string }
  /** A modifier alone: keep listening. */
  | { kind: 'modifier' }
  /** Escape or Tab: stop listening and keep the old combination. */
  | { kind: 'cancel' }
  /** A key with no Ctrl, Alt or Super, which would take typing from every app. */
  | { kind: 'needs-modifier' }
  /** A key Navaja cannot register on every OS. */
  | { kind: 'unsupported' };

export function record(event: KeyboardEvent): Recorded {
  if (event.key === 'Escape' || event.key === 'Tab') return { kind: 'cancel' };
  if (MODIFIER_KEYS.has(event.key)) return { kind: 'modifier' };
  if (!KEYS.includes(event.code)) return { kind: 'unsupported' };
  if (!event.ctrlKey && !event.altKey && !event.metaKey) return { kind: 'needs-modifier' };
  const parts = [
    event.ctrlKey && 'Control',
    event.altKey && 'Alt',
    event.shiftKey && 'Shift',
    event.metaKey && 'Super',
  ].filter((part): part is string => typeof part === 'string');
  return { kind: 'combination', value: [...parts, event.code].join('+') };
}

const KEY_LABELS: Record<string, string> = {
  PageUp: 'Page Up',
  PageDown: 'Page Down',
  ArrowUp: '↑',
  ArrowDown: '↓',
  ArrowLeft: '←',
  ArrowRight: '→',
  Minus: '-',
  Equal: '=',
  BracketLeft: '[',
  BracketRight: ']',
  Backslash: '\\',
  Semicolon: ';',
  Backquote: '`',
  Comma: ',',
  Period: '.',
  Slash: '/',
};

function keyLabel(code: string): string {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  return KEY_LABELS[code] ?? code;
}

const isWindows = (): boolean => /Windows/.test(navigator.userAgent);

/** "⌃⇧N" on macOS, "Ctrl+Shift+N" elsewhere, with Win or Super for Super. */
export function label(value: string): string {
  const parts = value.split('+');
  const key = keyLabel(parts.pop() ?? '');
  if (isMac()) {
    const symbols: Record<string, string> = { Control: '⌃', Alt: '⌥', Shift: '⇧', Super: '⌘' };
    return parts.map((part) => symbols[part] ?? part).join('') + key;
  }
  const names: Record<string, string> = {
    Control: 'Ctrl',
    Alt: 'Alt',
    Shift: 'Shift',
    Super: isWindows() ? 'Win' : 'Super',
  };
  return [...parts.map((part) => names[part] ?? part), key].join('+');
}
