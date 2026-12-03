<script lang="ts">
  // The one confirmation step every destructive action goes through
  // (architecture §6), on Bits UI's alert dialog: a modal that traps focus,
  // closes on Esc or Cancel without running anything, and ignores clicks
  // outside it, so only Confirm runs the action. Focus starts on Cancel, the
  // choice that changes nothing (WAI-ARIA APG, Alert Dialog), and goes back
  // to the control that opened the dialog when it closes. Custom views get it
  // through $lib/view-kit.
  import { AlertDialog } from 'bits-ui';
  import { t } from './i18n';

  let {
    open = $bindable(false),
    title,
    description,
    confirmLabel,
    cancelLabel = t('shell.confirm.cancel', 'Cancel'),
    returnFocus = null,
    onconfirm,
    oncancel,
  }: {
    /** Whether the dialog shows. Esc, Cancel and Confirm set it back to false. */
    open?: boolean;
    /** The question, such as "Stop this container?". */
    title: string;
    /** What the action does and what it can't undo. */
    description: string;
    /** Names the action ("Stop container"), never a bare "OK". */
    confirmLabel: string;
    cancelLabel?: string;
    /**
     * Where focus goes when the dialog closes, usually the control that opened
     * it. Without it, focus goes back to whatever had it when the dialog
     * opened; pass it when a click opens the dialog, since WebKit on macOS
     * doesn't focus a button on click.
     */
    returnFocus?: HTMLElement | null;
    /** Runs the action, once per opening. */
    onconfirm: () => void;
    /** Runs after Esc or Cancel closes the dialog. */
    oncancel?: () => void;
  } = $props();

  let cancel = $state<HTMLButtonElement | null>(null);
  let action = $state<HTMLButtonElement | null>(null);
  // What had focus when the dialog opened, for when no `returnFocus` is given.
  let opener: HTMLElement | null = null;
  // Set by Confirm, so a close that follows it isn't reported as a cancel.
  let confirmed = false;

  $effect.pre(() => {
    if (open) {
      confirmed = false;
      const active = document.activeElement;
      opener = active instanceof HTMLElement && active !== document.body ? active : null;
    }
  });

  function confirm() {
    // A second click, or Enter held down, lands after the first closed it.
    if (!open || confirmed) return;
    confirmed = true;
    open = false;
    onconfirm();
  }

  function openChanged(next: boolean) {
    if (!next && !confirmed) oncancel?.();
  }

  // WebKitGTK reports Shift+Tab with `key` "Unidentified" (code "Tab"), so
  // Bits UI's focus loop, which reads `key`, doesn't wrap it from Cancel back
  // to Confirm, and focus stayed on Cancel. Wrap it here in that case only.
  function wrapBackTab(event: KeyboardEvent) {
    if (event.key === 'Tab' || event.code !== 'Tab' || !event.shiftKey) return;
    if (document.activeElement !== cancel || !action) return;
    event.preventDefault();
    action.focus();
  }
</script>

<AlertDialog.Root bind:open onOpenChange={openChanged}>
  <AlertDialog.Portal>
    <AlertDialog.Overlay class="fixed inset-0 z-40 bg-black/40" />
    <AlertDialog.Content
      class="fixed top-1/2 left-1/2 z-50 flex w-[min(28rem,90vw)] -translate-x-1/2 -translate-y-1/2 flex-col gap-3 rounded-lg border border-line bg-surface p-5 text-fg shadow-xl"
      onOpenAutoFocus={(event) => {
        if (!cancel) return; // Bits UI then focuses the dialog itself
        event.preventDefault();
        cancel.focus();
      }}
      onkeydown={wrapBackTab}
      onCloseAutoFocus={(event) => {
        const target = returnFocus ?? opener;
        if (target?.isConnected) {
          event.preventDefault();
          target.focus();
        }
      }}
    >
      <AlertDialog.Title class="text-base font-semibold">{title}</AlertDialog.Title>
      <AlertDialog.Description class="text-sm text-muted">{description}</AlertDialog.Description>
      <div class="mt-2 flex justify-end gap-2">
        <AlertDialog.Cancel
          bind:ref={cancel}
          class="rounded-md border border-line bg-surface px-3 py-1.5 text-sm hover:bg-subtle"
        >
          {cancelLabel}
        </AlertDialog.Cancel>
        <AlertDialog.Action
          bind:ref={action}
          class="rounded-md bg-danger px-3 py-1.5 text-sm font-medium text-canvas hover:opacity-90"
          onclick={confirm}
        >
          {confirmLabel}
        </AlertDialog.Action>
      </div>
    </AlertDialog.Content>
  </AlertDialog.Portal>
</AlertDialog.Root>
