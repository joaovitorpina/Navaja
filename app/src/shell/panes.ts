// F6 and Shift+F6 move focus between the window's panes (architecture §6),
// as they do in browsers, VS Code, GNOME and Windows apps. A pane is any
// element marked `data-pane`, in document order: the sidebar's nav, the main
// area, and inside it a Transform tool's input and its output. Panes nest:
// focus in the editor is in the input pane, not in main.
//
// F6 goes back to the element last focused in the next pane, or else to that
// pane's first tab stop, or else to the pane itself, so keyboard users land
// where they left off without tabbing through each pane.

import { paneStep } from './keys';

export const PANE = '[data-pane]';

const TABBABLE = [
  'a[href]',
  'button:not([disabled])',
  'input:not([disabled]):not([type="hidden"])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[contenteditable="true"]',
  '[tabindex]',
].join(',');

/** Not hidden, not inert, and so able to hold focus. */
function shown(element: Element): boolean {
  return element.closest('[hidden], [inert], [aria-hidden="true"]') === null;
}

/** The innermost pane that holds `element`, or null. */
export function paneOf(element: Element | null): HTMLElement | null {
  return element?.closest<HTMLElement>(PANE) ?? null;
}

/** The panes that can take focus now, in document order. */
export function panes(root: ParentNode = document): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(PANE)).filter(shown);
}

function tabbable(element: HTMLElement): boolean {
  if (!element.matches(TABBABLE) || !shown(element)) return false;
  // An editable region (CodeMirror's) is a tab stop unless it opts out.
  const editable =
    element.getAttribute('contenteditable') === 'true' && !element.hasAttribute('tabindex');
  if (!editable && element.tabIndex < 0) return false;
  // A radio group is one tab stop: its checked radio, or its first.
  if (element instanceof HTMLInputElement && element.type === 'radio' && element.name) {
    const group = Array.from(
      element.ownerDocument.querySelectorAll<HTMLInputElement>(
        `input[type="radio"][name="${CSS.escape(element.name)}"]`,
      ),
    );
    const checked = group.find((radio) => radio.checked);
    return element === (checked ?? group[0]);
  }
  return true;
}

/** The pane's own first tab stop, outside the panes nested in it. */
function firstTabStop(pane: HTMLElement): HTMLElement | null {
  for (const element of pane.querySelectorAll<HTMLElement>(TABBABLE)) {
    if (paneOf(element) === pane && tabbable(element)) return element;
  }
  return null;
}

/** Focuses the pane itself, focusable only while it holds focus. */
function focusPane(pane: HTMLElement) {
  if (!pane.hasAttribute('tabindex')) {
    pane.setAttribute('tabindex', '-1');
    pane.addEventListener('blur', () => pane.removeAttribute('tabindex'), { once: true });
  }
  pane.focus();
}

/**
 * Wires F6 and Shift+F6 into `doc` and returns the cleanup. The key is
 * caught before it reaches the focused element, so CodeMirror can't keep it.
 * A modal dialog keeps focus to itself, so F6 does nothing while one is open.
 */
export function cyclePanes(doc: Document = document): () => void {
  const last = new WeakMap<HTMLElement, HTMLElement>();

  const remember = (event: FocusEvent) => {
    const target = event.target;
    if (!(target instanceof HTMLElement)) return;
    const pane = paneOf(target);
    if (pane && pane !== target) last.set(pane, target);
  };

  const target = (pane: HTMLElement): HTMLElement | null => {
    const previous = last.get(pane);
    if (previous?.isConnected && paneOf(previous) === pane && tabbable(previous)) {
      return previous;
    }
    return firstTabStop(pane);
  };

  const onKeydown = (event: KeyboardEvent) => {
    const step = paneStep(event);
    if (step === 0) return;
    const active = doc.activeElement;
    if (
      active?.closest('[role="dialog"], [role="alertdialog"]') ||
      doc.querySelector('[aria-modal="true"]')
    ) {
      return;
    }
    const all = panes(doc);
    if (all.length === 0) return;
    event.preventDefault();
    event.stopPropagation();

    const current = paneOf(active);
    const at = current ? all.indexOf(current) : -1;
    // From outside every pane, F6 starts at the first and Shift+F6 at the last.
    const index = at === -1 ? (step === 1 ? 0 : all.length - 1) : at + step;
    const next = all[(index + all.length) % all.length];
    if (!next) return;
    const element = target(next);
    if (element) element.focus();
    else focusPane(next);
  };

  doc.addEventListener('focusin', remember);
  doc.defaultView?.addEventListener('keydown', onKeydown, { capture: true });
  return () => {
    doc.removeEventListener('focusin', remember);
    doc.defaultView?.removeEventListener('keydown', onKeydown, { capture: true });
  };
}
