<script lang="ts">
  // One declared output, rendered by its format. The value's shape is
  // guaranteed by the registry's checks (crates/navaja-core/src/payload.rs).
  import type { BinaryValue } from '$bindings/BinaryValue';
  import type { Diagnostic } from '$bindings/Diagnostic';
  import type { KeyValueRow } from '$bindings/KeyValueRow';
  import type { OutputSpec } from '$bindings/OutputSpec';
  import type { JsonValue } from '$bindings/serde_json/JsonValue';
  import CopyButton from '$lib/CopyButton.svelte';
  import { t } from '$lib/i18n';
  import { BINARY_WHOLE_MAX_CHARS } from '../editor/size';
  import TextPreview from '../editor/TextPreview.svelte';
  import CodeOutput from './CodeOutput.svelte';

  let { toolId, spec, value }: { toolId: string; spec: OutputSpec; value: JsonValue | undefined } =
    $props();

  const label = $derived(t(`tool.${toolId}.output.${spec.key}`, spec.label));
  // Reveals belong to one result: every new value starts masked again.
  let revealed = $derived.by((): Record<number, boolean> => {
    void value;
    return {};
  });

  // Severity in words, so errors are not marked by colour alone (WCAG 1.4.1).
  const severityLabel = (severity: Diagnostic['severity']) =>
    ({
      error: t('shell.severity.error', 'Error'),
      warning: t('shell.severity.warning', 'Warning'),
      info: t('shell.severity.info', 'Info'),
    })[severity];

  /** "Line 3, column 7" for screen readers, which would read "3:7" as a ratio or a time. */
  const placeName = (line: number, column: number | null) =>
    `${t('shell.line', 'Line')} ${line}` +
    (column !== null ? `, ${t('shell.column', 'column')} ${column}` : '');
</script>

<!-- data-output: native copies that touch this region go through Rust (lib/copy.ts). -->
<section class="flex flex-col gap-2" aria-label={label} data-output>
  <h2 class="text-sm font-medium text-muted">{label}</h2>
  {#if value === null || value === undefined}
    <p class="text-sm text-muted">—</p>
  {:else if spec.format.kind === 'code'}
    <CodeOutput text={String(value)} lang={spec.format.lang} {label} />
  {:else if spec.format.kind === 'text'}
    {@const text = String(value)}
    <!-- Focusable so keyboard users can scroll long output. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <pre
      class="max-h-[60vh] overflow-auto rounded-md border border-line bg-surface p-3 font-mono text-sm break-all whitespace-pre-wrap"
      tabindex="0">{text}</pre>
    <div><CopyButton {text} /></div>
  {:else if spec.format.kind === 'key_value'}
    {@const rows = value as unknown as KeyValueRow[]}
    <table class="w-full border-collapse text-sm">
      <tbody>
        {#each rows as row, i (i)}
          <tr class="border-b border-line">
            <th scope="row" class="py-1.5 pr-4 text-left align-top font-medium">{row.key}</th>
            <td class="py-1.5 font-mono break-all">
              <!-- Secrets can't be selected, so they never reach the X11/Wayland primary selection. -->
              <span class={row.secret ? 'select-none' : undefined}>
                {#if row.secret && !revealed[i]}
                  <span aria-label={t('shell.hidden_value', 'Hidden value')}>••••••••</span>
                  <button
                    type="button"
                    class="ml-2 text-xs underline"
                    onclick={() => (revealed = { ...revealed, [i]: true })}
                    >{t('shell.reveal', 'Reveal')}</button
                  >
                {:else}
                  {row.value}
                {/if}
              </span>
              {#if row.note}<div class="font-sans text-xs text-muted">{row.note}</div>{/if}
            </td>
            <!-- Copies without revealing. -->
            <td class="py-1.5 pl-2 text-right align-top">
              <CopyButton text={row.value} name={`${t('shell.copy', 'Copy')}: ${row.key}`} />
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else if spec.format.kind === 'diagnostics'}
    {@const items = value as unknown as Diagnostic[]}
    {#if items.length === 0}
      <p class="text-sm text-muted">{t('shell.no_problems', 'No problems found.')}</p>
    {:else}
      <ul class="flex flex-col gap-1 text-sm">
        {#each items as item, i (i)}
          <li class:text-danger={item.severity === 'error'}>
            <span class="font-medium">{severityLabel(item.severity)}</span>
            {#if item.line !== null}
              <span class="font-mono"
                ><span aria-hidden="true"
                  >{item.line}{item.column !== null ? `:${item.column}` : ''}</span
                ><span class="sr-only">{placeName(item.line, item.column)}</span></span
              >
            {/if}
            {t(`error.${item.code}`, item.message)}
          </li>
        {/each}
      </ul>
    {/if}
  {:else if spec.format.kind === 'binary'}
    {@const binary = value as unknown as BinaryValue}
    {@const hexLabel = t('shell.copy_hex', 'Copy hex')}
    <p class="text-sm text-muted">
      {t('shell.binary_bytes', 'Binary data')} · {binary.len}
      {binary.len === 1 ? t('shell.byte', 'byte') : t('shell.bytes', 'bytes')}
    </p>
    {#if binary.hex.length > BINARY_WHOLE_MAX_CHARS}
      <!-- Over 256 KiB of hex (128 KiB of bytes): the start only, as Code output does. -->
      <TextPreview
        text={binary.hex}
        message={t('shell.output.too_large', 'Too large to show whole')}
      >
        {#snippet actions()}
          <CopyButton text={binary.hex} label={hexLabel} />
        {/snippet}
      </TextPreview>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre
        class="max-h-[40vh] overflow-auto rounded-md border border-line bg-surface p-3 font-mono text-sm break-all whitespace-pre-wrap"
        tabindex="0">{binary.hex}</pre>
      <div><CopyButton text={binary.hex} label={hexLabel} /></div>
    {/if}
  {:else}
    <p class="text-sm text-muted">
      {t('shell.unsupported_output', 'This output needs a newer version of Navaja.')}
    </p>
  {/if}
</section>
