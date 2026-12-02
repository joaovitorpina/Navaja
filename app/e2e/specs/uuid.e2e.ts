import { $, browser, expect } from '@wdio/globals';
import { goHome, selectOption } from '../support/app';
import { screenshot } from '../support/screenshot';

// The UUID generator's options, end to end: the choices made in the view
// reach the Rust tool, and its answer is what the view shows. The screenshot
// is the picture of done for this tool: five upper-case v7 UUIDs.

const V7_UPPER = /^[0-9A-F]{8}-[0-9A-F]{4}-7[0-9A-F]{3}-[89AB][0-9A-F]{3}-[0-9A-F]{12}$/;

async function openTool(): Promise<void> {
  await browser.execute(() => {
    window.location.hash = '#/tool/uuid';
  });
  await expect($('h1')).toHaveText('UUID generator');
}

/** The output's UUIDs, one per line. */
async function uuids(): Promise<string[]> {
  const text = await $('section[aria-label="UUIDs"] pre').getText();
  return text
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean);
}

describe('UUID generator', () => {
  beforeEach(async () => {
    await goHome();
    await openTool();
  });

  // Every spec drives the same app, so put the options back for the next one.
  afterEach(async () => {
    await openTool();
    await selectOption('#opt-uuid-version', 'v4');
    await $('#opt-uuid-count').setValue('1');
    if (await $('#opt-uuid-uppercase').isSelected()) await $('#opt-uuid-uppercase').click();
  });

  it('generates five upper-case v7 UUIDs', async () => {
    await selectOption('#opt-uuid-version', 'v7');
    await $('#opt-uuid-count').setValue('5');
    await $('#opt-uuid-uppercase').click();
    await $('button=Generate').click();

    await browser.waitUntil(
      async () => {
        const lines = await uuids();
        return lines.length === 5 && lines.every((line) => V7_UPPER.test(line));
      },
      { timeoutMsg: 'the output did not show five upper-case v7 UUIDs' },
    );
    await screenshot('uuid-five-v7-upper-case');
  });
});
