<script lang="ts">
  // ConfirmDialog as a view uses it, for ConfirmDialog.test.ts: a button that
  // opens it, as a view would.
  import ConfirmDialog from '$lib/ConfirmDialog.svelte';

  let {
    onconfirm,
    oncancel,
    passReturnFocus = false,
  }: { onconfirm: () => void; oncancel?: () => void; passReturnFocus?: boolean } = $props();

  let open = $state(false);
  let opener = $state<HTMLButtonElement | null>(null);
</script>

<button type="button" bind:this={opener} onclick={() => (open = true)}>Clean up</button>
<button type="button">Elsewhere</button>

<ConfirmDialog
  bind:open
  title="Delete 3 files?"
  description="They go to the trash, and the tool can’t bring them back."
  confirmLabel="Delete files"
  returnFocus={passReturnFocus ? opener : null}
  {onconfirm}
  {oncancel}
/>
