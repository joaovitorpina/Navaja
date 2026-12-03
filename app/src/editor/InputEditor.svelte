<script lang="ts">
  // A tool's text input, in the size bands of architecture §6 (./size.ts):
  // CodeMirror with language support, CodeMirror as plain text with a Run
  // button, or, over 10 MiB, a preview with Run and "Copy all", the text kept
  // out of the editor. Copies from it stay native: it holds the user's own
  // text and is never a `data-output` region (lib/copy.ts). In the language
  // band it marks a result's diagnostics in the text.
  import type { EditorView } from '@codemirror/view';
  import { untrack } from 'svelte';
  import type { Diagnostic } from '$bindings/Diagnostic';
  import CopyButton from '$lib/CopyButton.svelte';
  import { t } from '$lib/i18n';
  import { codeMirror, markersFor, showMarkers } from './codemirror';
  import { bandOf, bandOfText, type Band } from './size';
  import TextPreview from './TextPreview.svelte';

  let {
    value = '',
    lang = null,
    placeholder = null,
    label = t('shell.editor.input', 'Input'),
    band = $bindable(bandOfText(value)),
    diagnostics = null,
    onchange,
    onrun,
  }: {
    /** The starting text. */
    value?: string;
    /** `InputSpec.lang`. */
    lang?: string | null;
    placeholder?: string | null;
    /** The text box's accessible name. */
    label?: string;
    /** The current band, for the view to tell live runs from Run. */
    band?: Band;
    /**
     * A result's diagnostics and the text it ran on, to mark in the editor
     * (null clears them). Marked only in the language band, and only while
     * the editor holds that text: a result for text since edited leaves the
     * earlier markers, which move with the edits, until the next one.
     */
    diagnostics?: { input: string; items: readonly Diagnostic[] } | null;
    /** In the language band, the whole text after each change. */
    onchange?: (text: string) => void;
    /** Run, offered over 1 MiB instead of live runs, with the button pressed. */
    onrun?: (text: string, from: HTMLElement | null) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let outside = $state.raw<string | null>(band === 'outside' ? value : null);
  // svelte-ignore state_referenced_locally
  let seed = $state.raw(band === 'outside' ? '' : value);
  // The editor's text, read only when needed: in the plain band it can be 10 MiB.
  let current: () => string = () => seed;
  let view = $state.raw<EditorView | null>(null);

  $effect(() => {
    const editor = view;
    const result = band === 'language' ? diagnostics : null;
    if (!editor) return;
    untrack(() => {
      if (!result) showMarkers(editor, []);
      else if (editor.state.sliceDoc() === result.input) {
        const message = (item: Diagnostic) => t(`error.${item.code}`, item.message);
        showMarkers(editor, markersFor(editor.state.doc, result.items, message));
      }
    });
  });

  function changed(bytes: number, text: () => string) {
    current = text;
    band = bandOf(bytes);
    if (band === 'language') onchange?.(text());
  }

  function oversize(text: string) {
    outside = text;
    band = 'outside';
  }

  function clear() {
    outside = null;
    seed = '';
    current = () => '';
    band = 'language';
    onchange?.('');
  }
</script>

<div class="flex min-h-0 flex-1 flex-col gap-2">
  {#if outside === null}
    <div
      class="min-h-48 flex-1"
      {@attach codeMirror({
        doc: seed,
        lang,
        placeholder,
        label,
        onChange: changed,
        onOversize: oversize,
        onView: (next) => (view = next),
      })}
    ></div>
    {#if band === 'plain'}
      <div class="flex items-center gap-3">
        <button
          type="button"
          class="rounded-md border border-line bg-surface px-2.5 py-1 text-sm hover:bg-subtle"
          onclick={(e) => onrun?.(current(), e.currentTarget)}
          >{t('shell.editor.run', 'Run')}</button
        >
        <p class="text-sm text-muted">
          {t('shell.editor.large', 'Large text: plain editing, and it runs when you press Run.')}
        </p>
      </div>
    {/if}
  {:else}
    {@const text = outside}
    <TextPreview {text} {label} message={t('shell.editor.too_large', 'Too large to edit here')}>
      {#snippet actions()}
        <button
          type="button"
          class="rounded-md border border-line bg-surface px-2.5 py-1 text-sm hover:bg-subtle"
          onclick={(e) => onrun?.(text, e.currentTarget)}>{t('shell.editor.run', 'Run')}</button
        >
        <CopyButton {text} label={t('shell.editor.copy_all', 'Copy all')} />
        <button
          type="button"
          class="rounded-md border border-line bg-surface px-2.5 py-1 text-sm hover:bg-subtle"
          onclick={clear}>{t('shell.editor.clear', 'Clear')}</button
        >
      {/snippet}
    </TextPreview>
  {/if}
</div>
