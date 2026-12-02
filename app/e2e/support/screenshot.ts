import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { browser } from '@wdio/globals';

// Screenshots that show what a spec saw, so a person (or Claude, checking an
// issue) can look at the running app and not only at the assertions. Each
// run starts with an empty folder (wdio.conf.ts), CI uploads it from every OS
// as the `e2e-screenshots-<runner>` artifact, and a failed test adds one of
// its own (`failed-…`). WebDriver captures the page only: no window frame,
// tray or native popup.

/** Where every screenshot of a run goes, under the ignored e2e output folder. */
export const screenshotDir = fileURLToPath(new URL('../output/screenshots/', import.meta.url));

/** A file name from free text: lower case, words joined with hyphens. */
export function slug(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-|-$/g, '')
    .slice(0, 80);
}

/**
 * Saves the page as `<name>.png` in the screenshot folder. Name it after what
 * it should show (`uuid-five-v7-upper-case`), so the file says what to look
 * for. It waits a moment first, so a transition or a just-rendered result has
 * settled.
 */
export async function screenshot(name: string): Promise<string> {
  mkdirSync(screenshotDir, { recursive: true });
  await browser.pause(300);
  const file = join(screenshotDir, `${slug(name)}.png`);
  await browser.saveScreenshot(file);
  return file;
}
