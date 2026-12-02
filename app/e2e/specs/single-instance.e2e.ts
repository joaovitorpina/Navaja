import { spawnSync } from 'node:child_process';
import { browser, expect } from '@wdio/globals';
import { binary, FIRST_LAUNCH_TOKEN } from '../wdio.conf';
import { appLog, currentHash, goHome } from '../support/app';
import { screenshot } from '../support/screenshot';

// A second launch hands its arguments to the running window and exits with 0.
// On Linux it makes the single-instance plugin's D-Bus call itself and adds
// the launcher's activation token, which the plugin's own hand-off drops
// (roadmap M2b, item 8). The token is never logged: only whether one came.

/** A valid token, shaped like the ones GNOME hands its launches. */
const TOKEN = 'navaja-e2e-token/2541-6-host_TIME31337';
/** Dropped by args::parse: it holds a control character. */
const BAD_TOKEN_TEXT = 'navaja-e2e-bad';
const BAD_TOKEN = `${BAD_TOKEN_TEXT}\u0007token`;

const linux = process.platform === 'linux';

/** The second launch's own line, written once it handed itself over. */
const handedOver = (token: boolean) =>
  `handed the launch to the running instance activation_token=${String(token)}`;
/** The running window's line for each second launch it receives. */
const received = (token: boolean) => `second launch activation_token=${String(token)}`;

function count(text: string, line: string): number {
  return text.split(line).length - 1;
}

/**
 * Launches Navaja again with `--tool uuid` and, if given, `token` as the
 * launcher's XDG_ACTIVATION_TOKEN. The test environment's own token (the
 * first launch's) never comes along.
 */
function secondLaunch(token?: string): void {
  const env = { ...process.env };
  delete env.XDG_ACTIVATION_TOKEN;
  delete env.DESKTOP_STARTUP_ID;
  if (token !== undefined) env.XDG_ACTIVATION_TOKEN = token;
  // A second instance that failed to hand over would never exit on its own.
  // SIGKILL ends it at the timeout (under the Linux guard it ends strace,
  // which takes the app down with it) instead of leaving the run hanging.
  const second = spawnSync(binary, ['--tool', 'uuid'], {
    env,
    timeout: 20_000,
    killSignal: 'SIGKILL',
  });
  expect(second.status).toBe(0);
}

/**
 * Runs a second launch and checks what it must do everywhere: the running
 * window opens the tool, and the log gains the lines `lines` names, which
 * the log writer may add a moment later.
 */
async function handsOver(token: string | undefined, lines: string[]): Promise<void> {
  const before = appLog();
  secondLaunch(token);
  await browser.waitUntil(async () => (await currentHash()) === '#/tool/uuid', {
    timeoutMsg: 'the running window did not open the tool',
  });
  for (const line of lines) {
    await browser.waitUntil(() => count(appLog(), line) > count(before, line), {
      timeoutMsg: `the log has no new line "${line}"`,
    });
  }
}

describe('single instance', () => {
  beforeEach(goHome);

  it('a second launch hands --tool to the running window and exits', async () => {
    await handsOver(undefined, [...(linux ? [handedOver(false)] : []), received(false)]);
  });

  it('a second launch forwards a valid activation token', async () => {
    // Elsewhere the plugin hands the launch over, and the token stays behind.
    await handsOver(TOKEN, linux ? [handedOver(true), received(true)] : [received(false)]);
    await screenshot('single-instance-token-opens-uuid');
  });

  it('a second launch drops an activation token with a control character', async () => {
    await handsOver(BAD_TOKEN, [...(linux ? [handedOver(false)] : []), received(false)]);
  });

  it('no activation token reaches the log', () => {
    const log = appLog();
    expect(log).toContain(received(false));
    for (const token of [TOKEN, BAD_TOKEN_TEXT, FIRST_LAUNCH_TOKEN]) {
      expect(log).not.toContain(token);
    }
  });
});
