<script lang="ts">
  // A Code output in the input editor's size bands (architecture §6,
  // editor/size.ts): up to 1 MiB read-only CodeMirror with the `lang` hint's
  // highlighting, up to 10 MiB the same as plain text, and over that a preview
  // whose "Copy all" copies the whole value, never the preview. Every copy goes
  // through Rust (copy_text).
  import CopyButton from '$lib/CopyButton.svelte';
  import { t } from '$lib/i18n';
  import { codeViewer } from '../editor/codemirror';
  import { bandOfText } from '../editor/size';
  import TextPreview from '../editor/TextPreview.svelte';

  let { text, lang, label }: { text: string; lang: string; label: string } = $props();

  const band = $derived(bandOfText(text));
</script>

{#if band === 'outside'}
  <TextPreview {text} message={t('shell.output.too_large', 'Too large to show whole')}>
    {#snippet actions()}
      <CopyButton {text} label={t('shell.editor.copy_all', 'Copy all')} />
    {/snippet}
  </TextPreview>
{:else}
  <div {@attach codeViewer({ text, lang: band === 'language' ? lang : null, label })}></div>
  <div><CopyButton {text} /></div>
{/if}
