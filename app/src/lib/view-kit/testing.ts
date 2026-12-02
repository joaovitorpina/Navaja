// The test helpers a custom view's own tests (tools/<id>/ui/*.test.ts and
// *.spec.ts) may import. app/eslint/view-imports.js refuses this module in a
// view's other files, so none of it reaches a build. See docs/architecture.md §4.
export { expectNoAxeViolations } from '../../test/axe';
