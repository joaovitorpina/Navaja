// CodeMirror 6 as Svelte attachments (architecture §6): the input editor and
// the read-only viewer of Code output. InputEditor.svelte and
// generic/CodeOutput.svelte pick the size band; the editor keeps its own text
// inside its limit.
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands';
import { json } from '@codemirror/lang-json';
import { bracketMatching, HighlightStyle, syntaxHighlighting } from '@codemirror/language';
import { diagnosticCount, type Diagnostic as Marker, setDiagnostics } from '@codemirror/lint';
import { Compartment, EditorState, type Extension, type Text } from '@codemirror/state';
import {
  drawSelection,
  EditorView,
  highlightSpecialChars,
  keymap,
  placeholder as placeholderText,
} from '@codemirror/view';
import { tags } from '@lezer/highlight';
import type { Attachment } from 'svelte/attachments';
import type { Diagnostic } from '$bindings/Diagnostic';
import { copyText } from '$lib/ipc';
import { EDITOR_MAX_BYTES, LANGUAGE_MAX_BYTES, utf8Length } from './size';

/**
 * The line ending text brings in: CRLF when its first line break is CRLF,
 * otherwise LF; null when it has none. The editor keeps it (as VS Code does per
 * file), so a tool gets pasted Windows text with its CRLFs, and the Hash tool
 * matches `certutil` on the file (#55). CodeMirror can't store a mix, so a
 * text that mixes them takes its first one throughout.
 */
export function lineEndingOf(text: string): '\r\n' | '\n' | null {
  const at = text.search(/[\r\n]/);
  if (at < 0) return null;
  return text.startsWith('\r\n', at) ? '\r\n' : '\n';
}

const toCrlf = (text: string) => text.replace(/\r\n|\r|\n/g, '\r\n');

// LF is CodeMirror's default: it splits on any line break and joins with LF.
// CRLF splits on CRLF alone, so text coming in is converted first.
const separator = (ending: '\r\n' | '\n' | null) =>
  ending === '\r\n' ? EditorState.lineSeparator.of('\r\n') : [];

/** Language support by `InputSpec.lang` hint. A hint not listed here edits as plain text. */
const LANGUAGES: Record<string, () => Extension> = { json };

export interface EditorOptions {
  /** The starting text, at most EDITOR_MAX_BYTES. */
  doc: string;
  lang: string | null;
  placeholder: string | null;
  /** The text box's accessible name. */
  label: string;
  /** After each change: the text's size, and a getter, since the text can be 10 MiB. */
  onChange: (bytes: number, text: () => string) => void;
  /** A paste or drop that would pass EDITOR_MAX_BYTES: the whole new text, which the editor leaves out. */
  onOversize: (text: string) => void;
  /** The editor once it exists, and null once it is gone, for showMarkers. */
  onView?: (view: EditorView | null) => void;
}

export function codeMirror(options: EditorOptions): Attachment<HTMLElement> {
  return (parent) => {
    const language = new Compartment();
    const lineEnding = new Compartment();
    const support = options.lang ? LANGUAGES[options.lang] : undefined;
    const ending = lineEndingOf(options.doc);
    const doc = ending === '\r\n' ? toCrlf(options.doc) : options.doc;
    let bytes = utf8Length(ending === '\n' ? doc.replace(/\r\n?/g, '\n') : doc);
    let destroyed = false;
    const languageFor = (size: number) => (support && size <= LANGUAGE_MAX_BYTES ? support() : []);

    // The new whole text if `text` replaces [from, to), or null while it fits.
    const oversize = (view: EditorView, text: string, from: number, to: number) => {
      const { state } = view;
      const removed = utf8Length(state.sliceDoc(from, to));
      if (bytes - removed + utf8Length(text) <= EDITOR_MAX_BYTES) return null;
      return state.sliceDoc(0, from) + text + state.sliceDoc(to);
    };

    const view = new EditorView({
      parent,
      state: EditorState.create({
        doc,
        extensions: [
          history(),
          drawSelection(),
          highlightSpecialChars(),
          bracketMatching(),
          syntaxHighlighting(highlight),
          keymap.of([...defaultKeymap, ...historyKeymap]),
          options.placeholder ? placeholderText(options.placeholder) : [],
          EditorView.contentAttributes.of({ 'aria-label': options.label }),
          language.of(languageFor(bytes)),
          lineEnding.of(separator(ending)),
          EditorView.clipboardInputFilter.of((text, state) =>
            state.lineBreak === '\r\n' ? toCrlf(text) : text,
          ),
          theme,
          editorTheme,
          EditorView.domEventHandlers({
            paste(event, view) {
              const text = event.clipboardData?.getData('text/plain') ?? '';
              const { from, to } = view.state.selection.main;
              const whole = oversize(view, text, from, to);
              // A paste into an editor with no line break yet, or over all of
              // its text, sets the line ending; any other takes the editor's.
              const pasted = lineEndingOf(text);
              const sets =
                view.state.doc.lines === 1 || (from === 0 && to === view.state.doc.length);
              if (whole === null && pasted && sets && pasted !== view.state.lineBreak) {
                view.dispatch({ effects: lineEnding.reconfigure(separator(pasted)) });
              }
              if (whole === null) return false;
              event.preventDefault();
              options.onOversize(whole);
              return true;
            },
            drop(event, view) {
              // A dropped file would bypass the size bands; only text is taken.
              if (event.dataTransfer?.files.length) {
                event.preventDefault();
                return true;
              }
              const text = event.dataTransfer?.getData('text/plain') ?? '';
              const at = view.posAtCoords(event) ?? view.state.doc.length;
              const whole = oversize(view, text, at, at);
              if (whole === null) return false;
              event.preventDefault();
              options.onOversize(whole);
              return true;
            },
          }),
          EditorView.updateListener.of((update) => {
            const before = bytes;
            // A new line ending changes the size of every line break.
            const breaks = update.startState.doc.lines - 1;
            bytes += breaks * (update.state.lineBreak.length - update.startState.lineBreak.length);
            if (!update.docChanged) {
              if (before !== bytes) options.onChange(bytes, () => update.view.state.sliceDoc());
              return;
            }
            update.changes.iterChanges((fromA, toA, _fromB, _toB, inserted) => {
              bytes += utf8Length(inserted.sliceString(0, inserted.length, update.state.lineBreak));
              bytes -= utf8Length(update.startState.sliceDoc(fromA, toA));
            });
            if (before <= LANGUAGE_MAX_BYTES !== bytes <= LANGUAGE_MAX_BYTES) {
              // A view can't dispatch while it updates.
              const effects = language.reconfigure(languageFor(bytes));
              queueMicrotask(() => destroyed || update.view.dispatch({ effects }));
            }
            // sliceDoc joins lines with the editor's line ending; doc.toString() always uses LF.
            options.onChange(bytes, () => update.view.state.sliceDoc());
          }),
        ],
      }),
    });
    options.onView?.(view);
    return () => {
      destroyed = true;
      options.onView?.(null);
      view.destroy();
    };
  };
}

const isHighSurrogate = (unit: number) => unit >= 0xd800 && unit < 0xdc00;

/**
 * Where Rust's diagnostics fall in `doc` (architecture §6). A line is 1-based;
 * a column is 1-based in UTF-16 code units, as CodeMirror counts positions,
 * so an astral character before it counts as two. Both sides end a line at
 * `\n`, `\r\n` or `\r` (tools/json/format.rs). A marker covers the one
 * character at its column, both halves of an astral one, or the whole line
 * when there is no column; at the end of a line it is a point. A place past
 * the text is moved to its end. A diagnostic without a line has no place.
 */
export function markersFor(
  doc: Text,
  items: readonly Diagnostic[],
  message: (item: Diagnostic) => string,
): Marker[] {
  const markers: Marker[] = [];
  for (const item of items) {
    if (item.line === null) continue;
    const line = doc.line(Math.min(Math.max(item.line, 1), doc.lines));
    let from = line.from;
    let to = line.to;
    if (item.column !== null) {
      from = Math.min(line.from + Math.max(item.column, 1) - 1, line.to);
      const astral = from + 1 < line.to && isHighSurrogate(line.text.charCodeAt(from - line.from));
      to = from === line.to ? from : from + (astral ? 2 : 1);
    }
    markers.push({ from, to, severity: item.severity, message: message(item) });
  }
  return markers;
}

/** Replaces the editor's markers with `markers` (none clears them). */
export function showMarkers(view: EditorView, markers: readonly Marker[]) {
  if (markers.length === 0 && diagnosticCount(view.state) === 0) return;
  view.dispatch(setDiagnostics(view.state, markers));
}

// The app's light and dark tokens (app.css), so the editor follows the theme.
const theme = EditorView.theme({
  '&': {
    color: 'var(--color-fg)',
    backgroundColor: 'var(--color-surface)',
    border: '1px solid var(--color-line)',
    borderRadius: '0.375rem',
  },
  '&.cm-focused': { outline: '2px solid var(--color-accent)', outlineOffset: '1px' },
  '.cm-scroller': { fontFamily: 'var(--font-mono)', fontSize: '0.875rem', lineHeight: '1.5' },
  '.cm-content': { caretColor: 'var(--color-fg)', padding: '0.5rem 0' },
  '.cm-line': { padding: '0 0.75rem' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--color-fg)' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground':
    { backgroundColor: 'var(--color-subtle)' },
  '.cm-placeholder': { color: 'var(--color-muted)' },
  '&.cm-focused .cm-matchingBracket': {
    backgroundColor: 'var(--color-subtle)',
    outline: '1px solid var(--color-line)',
  },
  // Markers (markersFor) and their hover tooltip, in the theme's colours in
  // place of @codemirror/lint's fixed ones: errors in the danger colour,
  // warnings and notes in the accent.
  '.cm-lintRange-error, .cm-lintRange-warning, .cm-lintRange-info, .cm-lintRange-hint': {
    backgroundImage: 'none',
    textDecoration: 'underline wavy var(--color-accent)',
    textDecorationSkipInk: 'none',
    textUnderlineOffset: '3px',
  },
  '.cm-lintRange-error': { textDecorationColor: 'var(--color-danger)' },
  '.cm-lintPoint-error:after, .cm-lintPoint-warning:after, .cm-lintPoint-info:after, .cm-lintPoint-hint:after':
    { borderBottomColor: 'var(--color-accent)' },
  '.cm-lintPoint-error:after': { borderBottomColor: 'var(--color-danger)' },
  '.cm-tooltip': {
    color: 'var(--color-fg)',
    backgroundColor: 'var(--color-surface)',
    border: '1px solid var(--color-line)',
    borderRadius: '0.375rem',
  },
  '.cm-diagnostic-error, .cm-diagnostic-warning, .cm-diagnostic-info, .cm-diagnostic-hint': {
    borderLeft: '5px solid var(--color-accent)',
  },
  '.cm-diagnostic-error': { borderLeftColor: 'var(--color-danger)' },
});

// The input fills the space its view gives it.
const editorTheme = EditorView.theme({ '&': { height: '100%' } });

// Output is as tall as its text, up to the old <pre>'s 60vh, then scrolls.
const viewerTheme = EditorView.theme({
  '&': { maxHeight: '60vh' },
  '.cm-scroller': { overflow: 'auto' },
});

const highlight = HighlightStyle.define([
  { tag: tags.propertyName, color: 'var(--color-accent)' },
  { tag: [tags.number, tags.bool, tags.null], fontWeight: '600' },
  { tag: [tags.separator, tags.squareBracket, tags.brace], color: 'var(--color-muted)' },
  { tag: tags.invalid, color: 'var(--color-danger)' },
]);

export interface ViewerOptions {
  /** The output, at most EDITOR_MAX_BYTES. */
  text: string;
  /** `OutputKind::Code`'s hint; null shows plain text (over LANGUAGE_MAX_BYTES). */
  lang: string | null;
  /** The text box's accessible name. */
  label: string;
}

/** The selected text, ranges joined by line breaks, as CodeMirror copies it. */
const selectedText = (view: EditorView) =>
  view.state.selection.ranges
    .filter((range) => !range.empty)
    .map((range) => view.state.sliceDoc(range.from, range.to))
    .join(view.state.lineBreak);

/**
 * A copy (or cut, which can't remove anything here) from the viewer.
 * CodeMirror draws only the lines in view, so the DOM selection can't be
 * copied: the selection is taken from its state, and goes through Rust like
 * every copy of output (lib/copy.ts).
 */
function copyOutput(event: ClipboardEvent, view: EditorView): boolean {
  event.preventDefault();
  const text = selectedText(view);
  // Nothing to show on failure: the clipboard keeps what it had.
  if (text) copyText(text).catch(() => {});
  return true;
}

/**
 * Code output, read-only: highlighting from the `lang` hint, keyboard
 * selection and scrolling, and copies through Rust. Not editable, so the
 * content is `contenteditable="false"` (the data-folder check types its
 * canary into every editable element) and stays a `data-output` region's
 * text for lib/copy.ts.
 */
export function codeViewer(options: ViewerOptions): Attachment<HTMLElement> {
  return (parent) => {
    const ending = lineEndingOf(options.text);
    const support = options.lang ? LANGUAGES[options.lang] : undefined;
    const view = new EditorView({
      parent,
      state: EditorState.create({
        doc: ending === '\r\n' ? toCrlf(options.text) : options.text,
        extensions: [
          EditorState.readOnly.of(true),
          EditorView.editable.of(false),
          drawSelection(),
          highlightSpecialChars(),
          syntaxHighlighting(highlight),
          // Moving and selecting; readOnly stops the editing commands.
          keymap.of(defaultKeymap),
          support ? support() : [],
          separator(ending),
          // Not editable means not focusable: tabindex lets keyboard users in.
          EditorView.contentAttributes.of({
            'aria-label': options.label,
            'aria-readonly': 'true',
            tabindex: '0',
          }),
          theme,
          viewerTheme,
          EditorView.domEventHandlers({ copy: copyOutput, cut: copyOutput }),
        ],
      }),
    });
    return () => view.destroy();
  };
}
