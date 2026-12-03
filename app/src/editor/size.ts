// The input editor's size bands (architecture §6), at the sizes spike S3.1
// recorded (docs/spikes.md, S3.1). Sizes are UTF-8 bytes in MiB, as the spike
// measured them: "1 MB" here is 2^20 bytes.

/**
 * Up to this size the editor has full language support. At 1 MiB of JSON the
 * keystroke p95 was 41 ms or less on every OS; at 2 MiB it reached 120 ms on
 * macOS, so the band does not grow (S3.1).
 */
export const LANGUAGE_MAX_BYTES = 1 * 2 ** 20;

/**
 * Up to this size the text stays in the editor as plain text, with a Run
 * button. Plain text kept the keystroke p95 under 15 ms at 20 MiB, but above
 * 10 MiB a run's input takes 250 ms or more across Windows' IPC, so larger text
 * stays out of the editor and runs only on an explicit Run (S3.1, ADR 0005).
 */
export const EDITOR_MAX_BYTES = 10 * 2 ** 20;

/** How many characters of a text over EDITOR_MAX_BYTES a preview shows (TextPreview.svelte). */
export const PREVIEW_CHARS = 4000;

/**
 * A Binary output (generic/OutputView.svelte) shows hex longer than this as a
 * preview. Its box holds one unbroken string, which WebKitGTK took about
 * 0.8 ms per KiB to lay out (#58: 0.2 s at 256 KiB, 3.5 s at 4 MiB), and
 * splitting it into lines only made that about 3 times faster.
 */
export const BINARY_WHOLE_MAX_CHARS = 256 * 1024;

/** `language`: up to 1 MiB; `plain`: up to 10 MiB; `outside`: kept out of the editor. */
export type Band = 'language' | 'plain' | 'outside';

export function bandOf(bytes: number): Band {
  if (bytes <= LANGUAGE_MAX_BYTES) return 'language';
  if (bytes <= EDITOR_MAX_BYTES) return 'plain';
  return 'outside';
}

/** The UTF-8 length of `text`, without encoding it. Lone surrogates count as U+FFFD (3 bytes). */
export function utf8Length(text: string): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i);
    if (unit < 0x80) bytes += 1;
    else if (unit < 0x800) bytes += 2;
    else if (unit >= 0xd800 && unit < 0xdc00 && isLowSurrogate(text.charCodeAt(i + 1))) {
      bytes += 4;
      i++;
    } else bytes += 3;
  }
  return bytes;
}

const isLowSurrogate = (unit: number) => unit >= 0xdc00 && unit < 0xe000;

/**
 * The band of `text`. A UTF-16 unit is 1 to 3 UTF-8 bytes, so most texts are
 * placed by their length alone, without counting.
 */
export function bandOfText(text: string): Band {
  if (text.length * 3 <= LANGUAGE_MAX_BYTES) return 'language';
  if (text.length > EDITOR_MAX_BYTES) return 'outside';
  return bandOf(utf8Length(text));
}
