// Runs axe on rendered DOM and fails the test on any violation, so a view
// test checks what roadmap §2's definition of done asks: axe reports nothing.
// Custom-view tests in tools/<id>/ui/ reach it through $lib/view-kit/testing.
import axe from 'axe-core';

/**
 * Rules jsdom can't evaluate. It has no layout and computes no colours, so
 * contrast stays with a person (manual-qa.md).
 */
const UNSUPPORTED = { 'color-contrast': { enabled: false } } satisfies axe.RuleObject;

/**
 * A view renders inside the shell's <main>, so in a test of a view alone its
 * content is outside any landmark. Landmarks belong to the shell: its tests
 * render the whole App and pass `page`.
 */
const VIEW_ONLY = { region: { enabled: false } } satisfies axe.RuleObject;

/** One line per violation, then one per element it found. */
function describe(violations: axe.Result[]): string {
  return violations
    .flatMap((v) => [
      `${v.id} (${v.impact ?? 'no impact'}): ${v.help}. ${v.helpUrl}`,
      ...v.nodes.map((n) => `  ${n.target.join(' ')}: ${n.html}`),
    ])
    .join('\n');
}

/**
 * Fails when axe finds a violation in `root`, by default the whole document:
 * dialogs and menus render into portals outside a test's container. With
 * `page`, `root` holds a whole page, so its content must sit in landmarks.
 */
export async function expectNoAxeViolations(
  root: Element = document.body,
  { page = false }: { page?: boolean } = {},
): Promise<void> {
  const rules = page ? UNSUPPORTED : { ...UNSUPPORTED, ...VIEW_ONLY };
  const results = await axe.run(root, { rules, resultTypes: ['violations'] });
  if (results.violations.length > 0) {
    throw new Error(
      `axe found ${results.violations.length} violation(s):\n${describe(results.violations)}`,
    );
  }
}
