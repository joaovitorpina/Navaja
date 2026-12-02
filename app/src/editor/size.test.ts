import { describe, expect, it } from 'vitest';
import { bandOf, bandOfText, EDITOR_MAX_BYTES, LANGUAGE_MAX_BYTES, utf8Length } from './size';

describe('size bands', () => {
  it('uses the sizes S3.1 recorded, in MiB', () => {
    expect(LANGUAGE_MAX_BYTES).toBe(1_048_576);
    expect(EDITOR_MAX_BYTES).toBe(10_485_760);
  });

  it('counts UTF-8 bytes as TextEncoder does', () => {
    for (const text of ['', 'abc', 'é', '€', '𝄞', 'a€𝄞é\r\n', '\ud800', 'x\udc00y']) {
      expect(utf8Length(text), JSON.stringify(text)).toBe(new TextEncoder().encode(text).length);
    }
  });

  it('puts each size in its band, limits included', () => {
    expect(bandOf(0)).toBe('language');
    expect(bandOf(LANGUAGE_MAX_BYTES)).toBe('language');
    expect(bandOf(LANGUAGE_MAX_BYTES + 1)).toBe('plain');
    expect(bandOf(EDITOR_MAX_BYTES)).toBe('plain');
    expect(bandOf(EDITOR_MAX_BYTES + 1)).toBe('outside');
  });

  it('places text by its UTF-8 size, not its length', () => {
    // 400,000 characters of 3 bytes each: 1.14 MiB.
    expect(bandOfText('€'.repeat(400_000))).toBe('plain');
    expect(bandOfText('a'.repeat(400_000))).toBe('language');
    expect(bandOfText('a'.repeat(LANGUAGE_MAX_BYTES + 1))).toBe('plain');
    expect(bandOfText('é'.repeat(EDITOR_MAX_BYTES / 2 + 1))).toBe('outside');
    expect(bandOfText('a'.repeat(EDITOR_MAX_BYTES + 1))).toBe('outside');
  });
});
