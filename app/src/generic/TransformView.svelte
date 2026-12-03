<script lang="ts">
  // Input -> outputs, with modes (e.g. format/minify). Rendered from
  // TransformSpec: the modes, each mode's options, the input in the editor,
  // and the outputs. A live spec runs 150 ms after the last change while the
  // input is in the editor's language band (up to 1 MiB); larger input, or a
  // spec that isn't live, runs from Run (architecture §6). A destructive mode
  // runs only after ConfirmDialog, and never live (the registry keeps live
  // specs free of them). Diagnostics outputs are marked in the editor too.
  import { onMount, untrack } from 'svelte';
  import type { Diagnostic } from '$bindings/Diagnostic';
  import type { ToolError } from '$bindings/ToolError';
  import type { ToolMeta } from '$bindings/ToolMeta';
  import type { TransformSpec } from '$bindings/TransformSpec';
  import ConfirmDialog from '$lib/ConfirmDialog.svelte';
  import { t } from '$lib/i18n';
  import { type Run, type ToolInput, type ToolOutput, isToolOutput, runTool } from '$lib/ipc';
  import InputEditor from '../editor/InputEditor.svelte';
  import type { Band } from '../editor/size';
  import { defaultValues } from './options';
  import OptionControl from './OptionControl.svelte';
  import OutputView from './OutputView.svelte';

  let { meta, spec }: { meta: ToolMeta; spec: TransformSpec } = $props();

  /** Quiet time before a live run. */
  const DEBOUNCE_MS = 150;

  // Initial values only: ToolHost remounts this view for each tool.
  let mode = $state(untrack(() => spec.modes[0] ?? ''));
  // Every option's value, kept across mode switches; a run sends only the
  // current mode's (options.ts).
  let values = $state<ToolInput>(untrack(() => defaultValues(spec.options)));
  // The editor's text while it is in the language band; larger text reaches
  // a run through the editor's Run.
  let text = $state.raw('');
  let band = $state<Band>('language');
  let output = $state.raw<ToolOutput | null>(null);
  // The shown result's diagnostics, with the input it ran on, for the editor.
  let diagnostics = $state.raw<{ input: string; items: Diagnostic[] } | null>(null);
  let error = $state.raw<ToolError | null>(null);
  let running = $state(false);
  let form = $state<HTMLFormElement>();
  let current: Run | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // A destructive run waiting on the dialog: its input and the Run that asked.
  let asking = $state(false);
  let pending: string | null = null;
  let asker = $state.raw<HTMLElement | null>(null);

  const formId = $derived(`transform-${meta.id}`);
  const options = $derived(
    spec.options.filter((o) => o.modes.length === 0 || o.modes.includes(mode)),
  );
  const action = $derived(meta.actions.find((a) => a.id === mode));
  const actionLabel = $derived(t(`tool.${meta.id}.action.${mode}`, action?.label ?? mode));
  const destructive = $derived(action?.destructive ?? false);
  const live = $derived(spec.live && band === 'language' && !destructive);
  const diagnosticKeys = $derived(
    spec.outputs.filter((o) => o.format.kind === 'diagnostics').map((o) => o.key),
  );

  /** Every Diagnostics output's items, in the order the spec declares them. */
  function diagnosticsOf(value: ToolOutput): Diagnostic[] {
    return diagnosticKeys.flatMap((key) => {
      const items = value[key];
      return Array.isArray(items) ? (items as unknown as Diagnostic[]) : [];
    });
  }

  /** The current mode's option values, a plain snapshot (they are primitives). */
  function modeValues(): ToolInput {
    const sent: ToolInput = {};
    for (const option of options) {
      const value = values[option.key];
      if (value !== undefined) sent[option.key] = value;
    }
    return sent;
  }

  function run(input: string) {
    clearTimeout(timer);
    void current?.cancel();
    const started = runTool(meta.id, mode, { ...modeValues(), input });
    current = started;
    running = true;
    void started.result.then((result) => {
      if (current !== started) return; // superseded by a newer run
      running = false;
      if (!result.ok) {
        // The last result belongs to other input, so it goes with the error.
        error = result.error;
        output = null;
        diagnostics = null;
      } else if (isToolOutput(result.value)) {
        output = result.value;
        diagnostics = { input, items: diagnosticsOf(result.value) };
        error = null;
      } else {
        error = { code: 'core.ipc', message: 'malformed tool output', details: null };
        diagnostics = null;
      }
    });
  }

  /**
   * Run, from the button or the editor: shows the options' errors instead of
   * running, and asks first for a destructive mode. `from` is the Run that
   * was pressed, where focus goes back after the dialog.
   */
  function runNow(input: string, from: HTMLElement | null) {
    if (form && !form.reportValidity()) return;
    if (!destructive) {
      run(input);
      return;
    }
    pending = input;
    asker = from;
    asking = true;
  }

  function confirmed() {
    const input = pending;
    pending = null;
    if (input !== null) run(input);
  }

  // A live run follows every change of input, mode or option. Empty input
  // clears the result instead of running, so a tool never greets an empty
  // editor with an error.
  $effect(() => {
    const input = text;
    void mode;
    for (const option of options) void values[option.key];
    if (!live) {
      clearTimeout(timer);
      return;
    }
    untrack(() => {
      clearTimeout(timer);
      if (input === '') {
        void current?.cancel();
        current = null;
        running = false;
        output = null;
        diagnostics = null;
        error = null;
        return;
      }
      timer = setTimeout(() => {
        // Options the form refuses (a blank number) wait for a valid value.
        if (form && !form.checkValidity()) return;
        run(input);
      }, DEBOUNCE_MS);
    });
  });

  onMount(() => () => {
    clearTimeout(timer);
    void current?.cancel();
  });
</script>

<form
  id={formId}
  class="flex flex-wrap items-end gap-4"
  bind:this={form}
  onsubmit={(e) => {
    e.preventDefault();
    if (band === 'language') runNow(text, e.submitter);
  }}
>
  {#if spec.modes.length > 1}
    <fieldset class="flex flex-col gap-1 text-sm">
      <legend class="mb-1 text-muted">{t('shell.transform.mode', 'Mode')}</legend>
      <div class="flex overflow-hidden rounded-md border border-muted">
        {#each spec.modes as id (id)}
          {@const label = meta.actions.find((a) => a.id === id)?.label ?? id}
          <label
            class="cursor-pointer border-l border-muted px-3 py-1.5 first:border-l-0 has-checked:bg-accent has-checked:text-canvas has-focus-visible:outline-2 has-focus-visible:-outline-offset-4 has-focus-visible:outline-current"
          >
            <input
              type="radio"
              class="sr-only"
              name="mode-{meta.id}"
              value={id}
              bind:group={mode}
            />
            {t(`tool.${meta.id}.action.${id}`, label)}
          </label>
        {/each}
      </div>
    </fieldset>
  {/if}
  {#each options as option (option.key)}
    <OptionControl toolId={meta.id} {option} bind:value={values[option.key]} />
  {/each}
</form>

<!-- The input pane: F6 and Shift+F6 move between panes (shell/panes.ts). -->
<div class="flex flex-col gap-6" data-pane>
  <!-- A set height, so the editor fills it (codemirror.ts sets its height to 100%). -->
  <div class="flex h-72 flex-col">
    <InputEditor
      lang={spec.input.lang}
      placeholder={spec.input.placeholder}
      bind:band
      {diagnostics}
      onchange={(next) => (text = next)}
      onrun={runNow}
    />
  </div>
  {#if band === 'language' && !live}
    <div>
      <button
        type="submit"
        form={formId}
        class="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-canvas hover:opacity-90 disabled:opacity-50"
        aria-busy={running}
      >
        {t('shell.editor.run', 'Run')}
      </button>
    </div>
  {/if}
</div>

<ConfirmDialog
  bind:open={asking}
  title={t('shell.confirm.title', 'Run this action?')}
  description={t(
    'shell.confirm.destructive',
    'It can change or delete things outside Navaja, and it may not be possible to undo it.',
  )}
  confirmLabel={actionLabel}
  returnFocus={asker}
  onconfirm={confirmed}
  oncancel={() => (pending = null)}
/>

<!-- The output pane, named for when F6 lands on it with nothing to focus inside. -->
<div
  class="flex flex-col gap-6"
  role="group"
  aria-label={t('shell.pane.output', 'Output')}
  data-pane
>
  {#if error}
    <p role="alert" class="text-sm text-danger">{t(`error.${error.code}`, error.message)}</p>
  {/if}

  <div class="flex flex-col gap-6" aria-busy={running}>
    {#each spec.outputs as out (out.key)}
      <OutputView toolId={meta.id} spec={out} value={output?.[out.key]} />
    {/each}
  </div>
</div>
