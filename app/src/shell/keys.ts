export const isMac = (): boolean => /Mac|iPhone|iPad/.test(navigator.userAgent);

/** "⌘K" on macOS, "Ctrl K" elsewhere. */
export const shortcutLabel = (): string => (isMac() ? '⌘K' : 'Ctrl K');

/** What `aria-keyshortcuts` should announce on this platform. */
export const shortcutAria = (): string => (isMac() ? 'Meta+K' : 'Control+K');

const PRINTABLE_ASCII = /^[\x20-\x7e]$/;

/** Ctrl+K (Cmd+K on macOS) opens the command palette. */
export function isPaletteShortcut(event: KeyboardEvent): boolean {
  const modifier = isMac() ? event.metaKey : event.ctrlKey;
  if (!modifier || event.altKey || event.shiftKey) return false;
  // The letter K wherever the layout puts it (Dvorak, AZERTY). Non-Latin
  // layouts report their own letter (Cyrillic "л"), so fall back to the key
  // in the K position.
  return (
    event.key.toLowerCase() === 'k' || (!PRINTABLE_ASCII.test(event.key) && event.code === 'KeyK')
  );
}

/** 1 for F6, -1 for Shift+F6, 0 for any other key. */
export function paneStep(event: KeyboardEvent): 1 | -1 | 0 {
  // `code` too: WebKitGTK reports some keys with `key` "Unidentified".
  if (event.key !== 'F6' && event.code !== 'F6') return 0;
  // Ctrl+F6 and Alt+F6 belong to the window manager on some desktops.
  if (event.ctrlKey || event.altKey || event.metaKey) return 0;
  return event.shiftKey ? -1 : 1;
}
