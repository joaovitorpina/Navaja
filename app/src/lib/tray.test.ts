import { describe, expect, it, vi } from 'vitest';
import { otherTool, uuidTool } from '../test/fixtures';
import { TRAY_ITEMS, trayLabels } from './tray';

// Marks each text as t()'s, so a fallback sent past t() shows.
vi.mock('./i18n', () => ({ t: (key: string, fallback: string) => `t(${key}|${fallback})` }));

const pinned = { ...uuidTool, id: 'pinned', name: 'Pinned tool', tray: true };

describe('trayLabels', () => {
  it("sends t()'s text for every fixed tray item", () => {
    expect(TRAY_ITEMS.map(([key]) => key)).toEqual([
      'shell.tray.open',
      'shell.tray.search',
      'shell.tray.quit',
    ]);
    expect(trayLabels([])).toEqual({
      'shell.tray.open': 't(shell.tray.open|Open Navaja)',
      'shell.tray.search': 't(shell.tray.search|Search tools…)',
      'shell.tray.quit': 't(shell.tray.quit|Quit Navaja)',
    });
  });

  it("sends t()'s text for each tool with tray, under its name key", () => {
    const labels = trayLabels([uuidTool, pinned, otherTool]);
    expect(labels['tool.pinned.name']).toBe('t(tool.pinned.name|Pinned tool)');
    // Tools without tray have no entry in the menu.
    expect(labels).not.toHaveProperty('tool.uuid.name');
    expect(labels).not.toHaveProperty('tool.other.name');
    expect(Object.keys(labels)).toHaveLength(TRAY_ITEMS.length + 1);
  });
});
