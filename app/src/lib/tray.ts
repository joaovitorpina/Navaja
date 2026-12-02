// The tray menu's text. Rust builds the tray before the front end exists, so
// its items start with English fallbacks; shell_ready sends t()'s text for each
// item, keyed by its t() key, and Rust puts it in place (tray.rs).
import type { ToolMeta } from '$bindings/ToolMeta';
import { t } from './i18n';

/** The fixed items' keys and fallbacks, the same as tray.rs's. */
export const TRAY_ITEMS: readonly (readonly [key: string, fallback: string])[] = [
  ['shell.tray.open', 'Open Navaja'],
  ['shell.tray.search', 'Search tools…'],
  ['shell.tray.quit', 'Quit Navaja'],
];

/** t()'s text for every tray item: the fixed ones, then each tool with `tray`. */
export function trayLabels(tools: readonly ToolMeta[]): Record<string, string> {
  const labels: Record<string, string> = {};
  for (const [key, fallback] of TRAY_ITEMS) labels[key] = t(key, fallback);
  for (const tool of tools) {
    if (!tool.tray) continue;
    const key = `tool.${tool.id}.name`;
    labels[key] = t(key, tool.name);
  }
  return labels;
}
