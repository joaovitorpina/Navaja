import { copyText } from './ipc';

/** Marks a region that shows tool output; custom views add it to theirs. */
export const OUTPUT_ATTRIBUTE = 'data-output';

/**
 * Sends native copies (Ctrl/Cmd+C, the context menu) of tool output through
 * Rust, like the Copy button, so they get the clipboard-history exclusion
 * markers. The copy event fires where the selection starts, which can be
 * outside the output (Ctrl+A starts in the sidebar), so this listens on the
 * whole document and acts when the selection touches any output region.
 * Copies from text fields and the input editor stay native: they hold the
 * user's own input.
 * Installed once by the shell; returns the uninstaller.
 */
export function routeOutputCopies(doc: Document = document): () => void {
  const onCopy = (event: ClipboardEvent) => {
    // Already copied: Code output's viewer copies its selection through Rust itself.
    if (event.defaultPrevented) return;
    const active = doc.activeElement;
    if (active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement) return;
    // The input editor (CodeMirror) is a contenteditable, and handles its own copies.
    if (active instanceof HTMLElement && active.getAttribute('contenteditable') === 'true') return;
    const selection = doc.getSelection();
    if (!selection || selection.isCollapsed || !touchesOutput(doc, selection)) return;
    const text = selection.toString();
    if (!text) return;
    event.preventDefault();
    // Nothing to show on failure: the clipboard keeps what it had.
    copyText(text).catch(() => {});
  };
  doc.addEventListener('copy', onCopy);
  return () => doc.removeEventListener('copy', onCopy);
}

function touchesOutput(doc: Document, selection: Selection): boolean {
  const regions = doc.querySelectorAll(`[${OUTPUT_ATTRIBUTE}]`);
  for (let i = 0; i < selection.rangeCount; i++) {
    const range = selection.getRangeAt(i);
    for (const region of regions) {
      if (range.intersectsNode(region)) return true;
    }
  }
  return false;
}
