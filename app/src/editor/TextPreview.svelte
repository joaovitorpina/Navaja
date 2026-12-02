<script lang="ts">
  // The start of a text too large to show whole (over 10 MiB, ./size.ts), with
  // its size. The input editor (InputEditor.svelte) and Code output
  // (generic/CodeOutput.svelte) both use it; each brings its own buttons,
  // "Copy all" among them, so the whole text is never put in the page.
  import type { Snippet } from 'svelte';
  import { t } from '$lib/i18n';
  import { PREVIEW_CHARS, utf8Length } from './size';

  let {
    text,
    label,
    message,
    actions,
  }: {
    text: string;
    /** The region's accessible name; without one it is no region (an output is one already). */
    label?: string;
    /** What the text is too large for, before its size. */
    message: string;
    /** The buttons under the preview. */
    actions: Snippet;
  } = $props();

  const megabytes = $derived((utf8Length(text) / 2 ** 20).toFixed(1));
  const preview = $derived(text.slice(0, PREVIEW_CHARS));
</script>

<section class="flex min-h-0 flex-col gap-2" aria-label={label}>
  <p class="text-sm text-muted">
    {message} ({megabytes} MB). {t('shell.editor.preview', 'The preview shows its start.')}
  </p>
  <!-- Focusable so keyboard users can scroll the preview. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <pre
    class="max-h-[40vh] overflow-auto rounded-md border border-line bg-surface p-3 font-mono text-sm break-all whitespace-pre-wrap"
    tabindex="0">{preview}</pre>
  <div class="flex flex-wrap gap-2">{@render actions()}</div>
</section>
