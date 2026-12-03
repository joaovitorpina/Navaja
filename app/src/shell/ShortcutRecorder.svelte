<script lang="ts">
  import { t } from '$lib/i18n';
  import { label, record } from './hotkey';

  let {
    value,
    available,
    onchange,
  }: {
    /** The saved combination, if any. */
    value: string | null | undefined;
    /** False in a Wayland session, where Navaja registers none. */
    available: boolean;
    /** Saves a new combination, or none; rejects when it was not saved. */
    onchange: (value: string | null) => Promise<void>;
  } = $props();

  let recording = $state(false);
  let hint = $state<string | null>(null);

  function start() {
    recording = true;
    hint = null;
  }

  function stop() {
    recording = false;
  }

  async function onkeydown(event: KeyboardEvent) {
    if (!recording) return;
    const result = record(event);
    if (result.kind === 'cancel') {
      stop();
      // Escape stays here; Tab moves focus on as usual.
      if (event.key === 'Escape') event.preventDefault();
      event.stopPropagation();
      return;
    }
    // Everything else is the recorder's: no button press, no palette.
    event.preventDefault();
    event.stopPropagation();
    switch (result.kind) {
      case 'modifier':
        return;
      case 'needs-modifier':
        hint = t(
          'shell.settings.shortcut.needs_modifier',
          'Include Ctrl, Alt or the Super key, so the shortcut does not take a key other apps need.',
        );
        return;
      case 'unsupported':
        hint = t(
          'shell.settings.shortcut.unsupported',
          'Navaja can’t use that key. Try a letter, a digit or F1–F12.',
        );
        return;
      case 'combination':
        stop();
        hint = null;
        await onchange(result.value).catch(() => {});
    }
  }
</script>

<section class="flex flex-col gap-2" aria-labelledby="settings-shortcut">
  <h2 id="settings-shortcut" class="text-sm font-medium">
    {t('shell.settings.shortcut', 'Global shortcut')}
  </h2>
  {#if available}
    <p class="text-sm text-muted">
      {t('shell.settings.shortcut.about', 'Press it in any app to show or hide Navaja.')}
    </p>
    <p class="text-sm" id="settings-shortcut-current">
      {#if value}
        <kbd class="rounded border border-line px-1.5 py-0.5">{label(value)}</kbd>
      {:else}
        <span class="text-muted">{t('shell.settings.shortcut.none', 'No shortcut set.')}</span>
      {/if}
    </p>
    <div class="flex items-center gap-2 text-sm">
      <button
        type="button"
        class="rounded-md border border-line bg-surface px-2.5 py-1 hover:bg-subtle"
        class:ring-2={recording}
        aria-describedby="settings-shortcut-current"
        aria-pressed={recording}
        onclick={start}
        {onkeydown}
        onblur={stop}
      >
        {#if recording}
          {t('shell.settings.shortcut.listening', 'Press the keys… (Esc to cancel)')}
        {:else if value}
          {t('shell.settings.shortcut.change', 'Change shortcut')}
        {:else}
          {t('shell.settings.shortcut.record', 'Record a shortcut')}
        {/if}
      </button>
      {#if value && !recording}
        <button
          type="button"
          class="rounded-md border border-line bg-surface px-2.5 py-1 hover:bg-subtle"
          onclick={() => void onchange(null).catch(() => {})}
          >{t('shell.settings.shortcut.clear', 'Clear')}</button
        >
      {/if}
    </div>
    {#if hint}<p role="status" class="text-sm text-muted">{hint}</p>{/if}
  {:else}
    <p class="text-sm text-muted">
      {t(
        'shell.settings.shortcut.wayland',
        'In a Wayland session Navaja can’t register a global shortcut. Give your desktop a custom shortcut that runs this command instead:',
      )}
      <code class="rounded border border-line px-1">navaja --toggle</code>
    </p>
  {/if}
</section>
