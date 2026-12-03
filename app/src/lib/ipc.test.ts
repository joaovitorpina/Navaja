import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import { envelopeBytes } from '../test/fixtures';
import { RAW_MIN_BYTES, decodeEnvelope, encodeRawRequest, runTool } from './ipc';

const malformed = {
  ok: false,
  error: { code: 'core.ipc', message: 'malformed run_tool response', details: null },
};

describe('decodeEnvelope', () => {
  it('decodes raw JSON bytes from run_tool', () => {
    expect(decodeEnvelope(envelopeBytes({ ok: { uuids: 'a\nb' } }))).toEqual({
      ok: true,
      value: { uuids: 'a\nb' },
    });
  });

  it('decodes tool errors', () => {
    const error = {
      code: 'uuid.count_out_of_range',
      message: 'Choose between 1 and 10,000 UUIDs.',
      details: null,
    };
    expect(decodeEnvelope(envelopeBytes({ err: error }))).toEqual({ ok: false, error });
  });

  it('accepts already-parsed envelopes', () => {
    expect(decodeEnvelope({ ok: { x: 1 } })).toEqual({ ok: true, value: { x: 1 } });
  });

  it('decodes the number array of the postMessage IPC fallback', () => {
    const bytes = Array.from(new Uint8Array(envelopeBytes({ ok: { uuids: 'a' } })));
    expect(decodeEnvelope(bytes)).toEqual({ ok: true, value: { uuids: 'a' } });
  });

  it('turns any other shape into an explicit error', () => {
    const notJson = new TextEncoder().encode('{"ok": secret').buffer;
    for (const raw of [[], {}, null, undefined, 'text', 42, { err: 'x' }, notJson]) {
      expect(decodeEnvelope(raw)).toEqual(malformed);
    }
  });

  it('passes any JSON value through for custom views', () => {
    for (const value of ['x', 42, null, [1, 2], { rows: [] }]) {
      expect(decodeEnvelope(envelopeBytes({ ok: value }))).toEqual({ ok: true, value });
    }
  });
});

/** Escapes and 1-, 2-, 3- and 4-byte UTF-8. */
const TEXT = '{"a": "b\\n"}\r\n\té ñ € 中文 😀\0';
const LARGE = TEXT.repeat(Math.ceil(RAW_MIN_BYTES / TEXT.length) + 1);

/** A response with a raw tail, as raw_ipc.rs's encode_envelope writes it. */
function tailed(
  ok: Record<string, unknown>,
  texts: Record<string, string>,
  tweak?: (head: Record<string, unknown>) => void,
): Uint8Array {
  const encoder = new TextEncoder();
  const bytes = Object.entries(texts).map(([key, text]) => [key, encoder.encode(text)] as const);
  const head: Record<string, unknown> = {
    ok: { ...ok, ...Object.fromEntries(bytes.map(([key]) => [key, ''])) },
    tail: bytes.map(([key, text]) => [key, text.length]),
  };
  tweak?.(head);
  const json = encoder.encode(JSON.stringify(head));
  const parts = [Uint8Array.of(0, 0, 0, 0, 0), json, ...bytes.map(([, text]) => text)];
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  new DataView(out.buffer).setUint32(1, json.length, true);
  return out;
}

describe('decodeEnvelope with a raw tail', () => {
  it('puts each tail text back in its output', () => {
    const bytes = tailed({ n: 1, small: 's' }, { text: LARGE, other: 'é'.repeat(10) });
    const expected = { ok: true, value: { n: 1, small: 's', text: LARGE, other: 'é'.repeat(10) } };
    expect(decodeEnvelope(bytes.buffer)).toEqual(expected);
    // A view on a larger buffer, and the postMessage fallback's numbers.
    const padded = new Uint8Array(bytes.length + 8);
    padded.set(bytes, 4);
    expect(decodeEnvelope(padded.subarray(4, 4 + bytes.length))).toEqual(expected);
    expect(decodeEnvelope(Array.from(tailed({}, { t: TEXT })))).toEqual({
      ok: true,
      value: { t: TEXT },
    });
  });

  it('turns a tail that does not add up into an explicit error', () => {
    const good = tailed({}, { text: TEXT });
    const bad = [
      good.subarray(0, good.length - 1),
      Uint8Array.from([...good, 0x61]),
      good.subarray(0, 4),
      tailed({}, { text: TEXT }, (head) => (head.tail = [['text', 9999]])),
      tailed({}, { text: TEXT }, (head) => (head.tail = [['missing', 3]])),
      tailed({ text: 'x' }, {}, (head) => (head.tail = [['text', 0]])),
      tailed({}, { text: TEXT }, (head) => (head.tail = [['text', -1]])),
      tailed({}, { text: TEXT }, (head) => (head.tail = 'text')),
      tailed({}, { text: TEXT }, (head) => (head.ok = 'text')),
      tailed({}, { text: TEXT }, (head) => {
        head.ok = JSON.parse('{"__proto__": ""}');
        head.tail = [['__proto__', new TextEncoder().encode(TEXT).length]];
      }),
    ];
    const lying = new Uint8Array(good);
    new DataView(lying.buffer).setUint32(1, 0xffffffff, true);
    bad.push(lying);
    for (const bytes of bad) expect(decodeEnvelope(bytes)).toEqual(malformed);
  });
});

describe('encodeRawRequest', () => {
  it('frames the head and the texts as raw_ipc.rs reads them', () => {
    const body = encodeRawRequest(
      { tool: 'json', action: 'format', runId: 'r1', progress: '__CHANNEL__:3' },
      { input: TEXT, other: 'é', indent: 2 },
      ['input', 'other'],
    );
    const length = new DataView(body.buffer).getUint32(0, true);
    const head = JSON.parse(new TextDecoder().decode(body.subarray(4, 4 + length)));
    const textBytes = new TextEncoder().encode(TEXT).length;
    expect(head).toEqual({
      tool: 'json',
      action: 'format',
      runId: 'r1',
      progress: '__CHANNEL__:3',
      input: { indent: 2 },
      tail: [
        ['input', textBytes],
        ['other', 2],
      ],
    });
    expect(new TextDecoder().decode(body.subarray(4 + length))).toBe(TEXT + 'é');
    expect(body.length).toBe(4 + length + textBytes + 2);
  });
});

describe('runTool', () => {
  afterEach(() => clearMocks());

  /** Records each call's command and arguments, and echoes the input back. */
  function echo(): { cmd: string; args: unknown }[] {
    const calls: { cmd: string; args: unknown }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'run_tool') return envelopeBytes({ ok: (args as { input: never }).input });
      if (cmd === 'run_tool_raw') {
        const body = args as Uint8Array;
        const length = new DataView(body.buffer, body.byteOffset).getUint32(0, true);
        const head = JSON.parse(new TextDecoder().decode(body.subarray(4, 4 + length)));
        const text = new TextDecoder().decode(body.subarray(4 + length));
        return tailed(head.input, { [head.tail[0][0]]: text }).buffer;
      }
      return null;
    });
    return calls;
  }

  it('keeps input at the size on run_tool', async () => {
    const calls = echo();
    const atSize = 'a'.repeat(RAW_MIN_BYTES);
    const run = runTool('json', 'format', { input: atSize, indent: 2 });
    expect(await run.result).toEqual({ ok: true, value: { input: atSize, indent: 2 } });
    expect(calls.map((c) => c.cmd)).toEqual(['run_tool']);
  });

  it('sends a text over the size through run_tool_raw and gets it back whole', async () => {
    const calls = echo();
    // Fewer UTF-16 units than the size, more UTF-8 bytes.
    const multibyte = '€'.repeat(RAW_MIN_BYTES / 2);
    for (const input of [LARGE, multibyte, 'a'.repeat(RAW_MIN_BYTES + 1)]) {
      const run = runTool('json', 'format', { input, indent: 2 });
      expect(await run.result).toEqual({ ok: true, value: { input, indent: 2 } });
    }
    expect(calls.map((c) => c.cmd)).toEqual(['run_tool_raw', 'run_tool_raw', 'run_tool_raw']);
    expect(calls[0]?.args).toBeInstanceOf(Uint8Array);
  });
});
