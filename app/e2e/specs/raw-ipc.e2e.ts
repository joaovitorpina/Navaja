import { browser, expect } from '@wdio/globals';

// Large text across the IPC as raw bytes (ADR 0005, #187), end to end on the
// real webview: 20 MiB in through run_tool_raw, 20 MiB back through the raw
// output tail, byte for byte. The page calls its own IPC client, which the
// end-to-end front end hands over (VITE_NAVAJA_E2E, app/src/main.ts), and the
// e2e build's echo tool (app/src-tauri/src/e2e_tools.rs) returns the text.

const MIB = 2 ** 20;

interface Outcome {
  ok: boolean;
  /** The text came back exactly as sent. */
  same: boolean;
  /** UTF-8 bytes sent, and received. */
  sent: number;
  received: number;
  code: string | null;
  message: string | null;
  ms: number;
}

/**
 * Runs the echo tool in the page with `chunk` repeated to `mib` MiB, sent
 * whole (`times` 1) or once and repeated in Rust (`times` > 1).
 */
async function echo(mib: number, mode: 'input' | 'output'): Promise<Outcome> {
  return await browser.execute(
    async (mib, mode, MIB) => {
      type Result =
        | { ok: true; value: { text: string } }
        | { ok: false; error: { code: string; message: string } };
      const e2e = (
        window as unknown as {
          __navajaE2E?: { runTool: (...args: unknown[]) => { result: Promise<Result> } };
        }
      ).__navajaE2E;
      if (!e2e)
        throw new Error(
          'no __navajaE2E: build the front end with VITE_NAVAJA_E2E=1 (app/src/main.ts)',
        );
      // Quotes, backslashes, escapes, CRLF, tabs, NUL, and 2-, 3- and 4-byte UTF-8.
      const chunk = '{"a": "b\\n", "q": "\\"x\\""}\r\n\té ñ ü € 中文 ✓ 😀\u0000\\u00e9\n';
      const encoder = new TextEncoder();
      const times = Math.ceil((mib * MIB) / encoder.encode(chunk).length);
      const text = chunk.repeat(times);
      const input = mode === 'input' ? { text } : { text: chunk, times };
      const started = performance.now();
      const result = await e2e.runTool('e2e_echo', 'echo', input).result;
      const ms = performance.now() - started;
      const back = result.ok ? result.value.text : '';
      return {
        ok: result.ok,
        same: back === text,
        sent: encoder.encode(text).length,
        received: encoder.encode(back).length,
        code: result.ok ? null : result.error.code,
        message: result.ok ? null : result.error.message,
        ms,
      };
    },
    mib,
    mode,
    MIB,
  );
}

describe('Raw IPC for large text', () => {
  it('sends 20 MiB in through run_tool_raw and gets it back byte for byte', async () => {
    const outcome = await echo(20, 'input');
    console.log(`raw IPC, 20 MiB in and out: ${JSON.stringify(outcome)}`);
    expect(outcome).toMatchObject({ ok: true, same: true, code: null });
    expect(outcome.sent).toBeGreaterThanOrEqual(20 * MIB);
    expect(outcome.received).toBe(outcome.sent);
  });

  it('gets a 20 MiB output back through the raw tail of run_tool', async () => {
    const outcome = await echo(20, 'output');
    console.log(`raw IPC, 20 MiB out: ${JSON.stringify(outcome)}`);
    expect(outcome).toMatchObject({ ok: true, same: true, code: null });
    expect(outcome.received).toBeGreaterThanOrEqual(20 * MIB);
  });

  it('refuses an input over 64 MiB as run_tool does', async () => {
    const outcome = await echo(65, 'input');
    expect(outcome).toMatchObject({
      ok: false,
      code: 'core.invalid_input',
      message: 'The input is too large.',
    });
  });
});
