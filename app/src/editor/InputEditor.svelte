<script lang="ts">
  // A tool's text input, in the size bands of architecture §6 (./size.ts):
  // CodeMirror with language support, CodeMirror as plain text with a Run
  // button, or, over 10 MiB, a preview with Run and "Copy all", the text kept
  // out of the editor. Copies from it stay native: it holds the user's own
  // text and is never a `data-output` region (lib/copy.ts).
  import CopyButton from '$lib/CopyButton.svelte';
  import { t } from '$lib/i18n';
  import { codeMirror } from './codemirror';
  import { bandOf, bandOfText, utf8Length, type Band } from './size';

  let {
    value = '',
    lang = null,
    placeholder = null,
    label = t('shell.editor.input', 'Input'),
    band = $bindable(bandOfText(value)),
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
    /** In the language band, the whole text after each change. */
    onchange?: (text: string) => void;
    /** Run, offered over 1 MiB instead of live runs. */
    onrun?: (text: string) => void;
  } = $props();

  // How many characters of text over 10 MiB are shown.
  const PREVIEW_CHARS = 4000;

  // svelte-ignore state_referenced_locally
  let outside = $state.raw<string | null>(band === 'outside' ? value : null);
  // svelte-ignore state_referenced_locally
  let seed = $state.raw(band === 'outside' ? '' : value);
  // The editor's text, read only when needed: in the plain band it can be 10 MiB.
  let current: () => string = () => seed;

  const megabytes = (text: string) => (utf8Length(text) / 2 ** 20).toFixed(1);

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
      })}
    ></div>
    {#if band === 'plain'}
      <div class="flex items-center gap-3">
        <button
          type="button"
          class="rounded-md border border-line bg-surface px-2.5 py-1 text-sm hover:bg-subtle"
          onclick={() => onrun?.(current())}>{t('shell.editor.run', 'Run')}</button
        >
        <p class="text-sm text-muted">
          {t('shell.editor.large', 'Large text: plain editing, and it runs when you press Run.')}
        </p>
      </div>
    {/if}
  {:else}
    {@const preview = outside.slice(0, PREVIEW_CHARS)}
    <section class="flex min-h-0 flex-col gap-2" aria-label={label}>
      <p class="text-sm text-muted">
        {t('shell.editor.too_large', 'Too large to edit here')} ({megabytes(outside)} MB). {t(
          'shell.editor.preview',
          'The preview shows its start.',
        )}
      </p>
      <!-- Focusable so keyboard users can scroll the preview. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre
        class="max-h-[40vh] overflow-auto rounded-md border border-line bg-surface p-3 font-mono text-sm break-all whitespace-pre-wrap"
        tabindex="0">{preview}</pre>
      <div class="flex flex-wrap gap-2">
        <button
          type="button"
          class="rounded-md border border-line bg-surface px-2.5 py-1 text-sm hover:bg-subtle"
          onclick={() => outside !== null && onrun?.(outside)}
          >{t('shell.editor.run', 'Run')}</button
        >
        <CopyButton text={outside} label={t('shell.editor.copy_all', 'Copy all')} />
        <button
          type="button"
          class="rounded-md border border-line bg-surface px-2.5 py-1 text-sm hover:bg-subtle"
          onclick={clear}>{t('shell.editor.clear', 'Clear')}</button
        >
      </div>
    </section>
  {/if}
</div>
