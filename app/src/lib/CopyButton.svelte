<script lang="ts">
  import { copyText } from './ipc';
  import { t } from './i18n';

  // `name` is the accessible name when several buttons share one label.
  let {
    text,
    label = t('shell.copy', 'Copy'),
    name,
  }: { text: string; label?: string; name?: string } = $props();

  let state = $state<'idle' | 'copied' | 'failed'>('idle');

  async function copy() {
    try {
      await copyText(text);
      state = 'copied';
    } catch {
      state = 'failed';
    }
    setTimeout(() => (state = 'idle'), 1500);
  }
</script>

<button
  type="button"
  class="rounded-md border border-line bg-surface px-2.5 py-1 text-sm hover:bg-subtle"
  aria-label={name}
  onclick={copy}
>
  {#if state === 'copied'}{t('shell.copied', 'Copied')}{:else if state === 'failed'}{t(
      'shell.copy_failed',
      'Copy failed',
    )}{:else}{label}{/if}
</button>
<!-- Announces the result: a button with `name` keeps that name, so its visible text isn't read. -->
<span class="sr-only" aria-live="polite"
  >{state === 'copied'
    ? t('shell.copied', 'Copied')
    : state === 'failed'
      ? t('shell.copy_failed', 'Copy failed')
      : ''}</span
>
