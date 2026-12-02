import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { $, browser, expect } from '@wdio/globals';

export const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

/**
 * Puts the shared app on Home with no dialog open. Every spec drives the same
 * process, so none may rely on the route an earlier spec left behind.
 */
export async function goHome(): Promise<void> {
  await browser.execute(() => {
    window.location.hash = '#/';
  });
  await expect($('h1')).toHaveText('Navaja');
  await expect($('[role="dialog"]')).not.toBeExisting();
}

/** The page's current route (its location hash). */
export function currentHash(): Promise<string> {
  return browser.execute(() => window.location.hash);
}

/**
 * Picks `value` in the native `<select>` matched by `selector`, as a change
 * by the user would, and checks that it took. WebKitGTK's embedded WebDriver
 * can't drive a native `<select>`: `selectByVisibleText` and arrow keys both
 * leave it unchanged on Linux. So this sets the value from script and fires
 * the events a real change fires, the same way on every OS.
 */
export async function selectOption(selector: string, value: string): Promise<void> {
  await browser.execute(
    (selector, value) => {
      const select = document.querySelector<HTMLSelectElement>(selector);
      if (!select) throw new Error(`no <select> matches ${selector}`);
      select.value = value;
      select.dispatchEvent(new Event('input', { bubbles: true }));
      select.dispatchEvent(new Event('change', { bubbles: true }));
    },
    selector,
    value,
  );
  await expect($(selector)).toHaveValue(value);
}

/**
 * The app's own log lines, from every log file in `appDir`/logs (wdio.conf.ts
 * makes a fresh NAVAJA_APP_DIR for each run). Empty before the first line.
 */
export function appLog(appDir = process.env.NAVAJA_APP_DIR): string {
  if (!appDir) throw new Error('NAVAJA_APP_DIR is not set; wdio.conf.ts sets it for each run');
  const logs = join(appDir, 'logs');
  try {
    return readdirSync(logs)
      .sort()
      .map((file) => readFileSync(join(logs, file), 'utf8'))
      .join('');
  } catch {
    return '';
  }
}
