// The import allowlist for custom views in tools/<id>/ui/ (docs/architecture.md §4).
// A view reaches the shell only through $lib/view-kit, so the shell can change
// behind that module without touching any tool.
import path from 'node:path';

/**
 * What a view's own tests may import besides a view's own list: the packages
 * S2.2 made resolvable from tools/, and the shell's test helpers (axe).
 */
const TEST_SPECIFIERS = new Set([
  'vitest',
  '@testing-library/svelte',
  '@tauri-apps/api/mocks',
  '$lib/view-kit/testing',
]);

/**
 * Svelte's public entry points for code in the browser. Not svelte/internal
 * (private), svelte/compiler or svelte/server, which have no place in a
 * webview, and not svelte/renderer (Svelte 5.59), which renders components
 * into non-DOM targets: a view renders into the shell's DOM. A test compares
 * this list with the exports of the installed Svelte.
 */
export const SVELTE_ENTRIES = new Set([
  'svelte',
  'svelte/action',
  'svelte/animate',
  'svelte/attachments',
  'svelte/easing',
  'svelte/elements',
  'svelte/events',
  'svelte/legacy',
  'svelte/motion',
  'svelte/reactivity',
  'svelte/reactivity/window',
  'svelte/store',
  'svelte/transition',
]);

/**
 * Vitest's calls that take a module specifier, on `vi` and its alias `vitest`.
 * Vitest resolves it through the same aliases as an import, and importActual
 * loads the module itself.
 */
const VITEST_MODULE_CALLS = new Set([
  'mock',
  'doMock',
  'unmock',
  'doUnmock',
  'importActual',
  'importMock',
]);

/**
 * The names a view's test reaches Vitest's `vi` object by. The rule keeps
 * that object under these names, so it can find each call above.
 */
const VITEST_OBJECTS = new Set(['vi', 'vitest']);

/** The only forms a test may name 'vitest' in: an import declaration, a type. */
const STATIC_IMPORT = new Set(['ImportDeclaration', 'TSImportType']);

/** The nodes a JSX element or fragment parses to. */
const JSX = new Set(['JSXElement', 'JSXFragment']);

const TEST_FILE = /\.(test|spec)\.ts$/;
const BINDING = /^\$bindings(\/[A-Za-z0-9_-]+)+$/;

const ALLOWED =
  'relative paths inside its own tools/<id>/ui/ folder, svelte and its browser subpaths ' +
  '(not svelte/internal, svelte/compiler, svelte/server or svelte/renderer), $lib/view-kit and ' +
  '$bindings/<name>';
const ALLOWED_IN_TESTS =
  `${ALLOWED}; its *.test.ts and *.spec.ts files also vitest, ` +
  '@testing-library/svelte, @tauri-apps/api/mocks and $lib/view-kit/testing';
const SEE = 'See docs/architecture.md §4.';

/**
 * `filename` with forward slashes, so that path.posix works on it on every
 * OS, and normalized as path.posix.join normalizes the paths it is compared
 * with: a UNC (\\host\share\…) or \\?\ name would otherwise keep a leading
 * `//` that the joined paths lose. A name with no folder (`<input>`) gets
 * one, so `..` still leaves it.
 * @param {string} filename
 */
function posix(filename) {
  const file = path.posix.normalize(filename.replaceAll('\\', '/'));
  return file.startsWith('/') || /^[A-Za-z]:\//.test(file) ? file : `/unnamed/${file}`;
}

/**
 * The tools/<id>/ui folder that holds `file`, ending in a slash. Outside one,
 * the file's own folder, so a relative import still may not climb out.
 * @param {string} file
 */
function uiRoot(file) {
  const root = /^(.*\/tools\/[^/]+\/ui)\//.exec(file)?.[1] ?? path.posix.dirname(file);
  return root.endsWith('/') ? root : `${root}/`;
}

/** @param {string} specifier */
function isRelative(specifier) {
  return (
    specifier === '.' ||
    specifier === '..' ||
    specifier.startsWith('./') ||
    specifier.startsWith('../')
  );
}

/**
 * Whether a relative specifier stays inside the view's ui folder. It is
 * checked with and without its ?query or #hash, since Vite strips them. Back
 * slashes and percent escapes are refused: some resolvers read them as
 * separators or decode them, so this check could disagree with the build.
 * @param {string} file
 * @param {string} specifier
 */
function staysInside(file, specifier) {
  if (/[\\%]/.test(specifier)) return false;
  const root = uiRoot(file);
  const from = path.posix.dirname(file);
  const bare = specifier.replace(/[?#].*$/s, '');
  return [specifier, bare].every((s) => `${path.posix.join(from, s)}/`.startsWith(root));
}

/**
 * @param {string} file
 * @param {string} specifier
 */
function isAllowed(file, specifier) {
  if (isRelative(specifier)) return staysInside(file, specifier);
  if (SVELTE_ENTRIES.has(specifier)) return true;
  if (specifier === '$lib/view-kit') return true;
  if (BINDING.test(specifier)) return true;
  return TEST_FILE.test(file) && TEST_SPECIFIERS.has(specifier);
}

/**
 * The string a specifier node spells, or undefined when it is computed.
 * @param {any} node
 * @returns {string | undefined}
 */
function literal(node) {
  if (node?.type === 'Literal' && typeof node.value === 'string') return node.value;
  if (node?.type === 'TemplateLiteral' && node.expressions.length === 0) {
    return node.quasis[0]?.value.cooked ?? undefined;
  }
  return undefined;
}

/**
 * Whether `node` is `import.meta`.
 * @param {any} node
 */
function isImportMeta(node) {
  return (
    node?.type === 'MetaProperty' && node.meta.name === 'import' && node.property.name === 'meta'
  );
}

/**
 * The property name a member expression reads, when it is spelled out.
 * @param {any} node
 */
function propertyName(node) {
  return node.computed ? literal(node.property) : node.property.name;
}

/**
 * The name of Vitest's call that takes a module specifier, when `node` reads
 * one: `vi.mock`, `vitest['importActual']`. Any object counts, as `vi`
 * methods such as resetModules return `vi`.
 * @param {any} node
 * @returns {string | undefined}
 */
function moduleCallName(node) {
  if (node?.type !== 'MemberExpression') return undefined;
  const name = propertyName(node);
  return typeof name === 'string' && VITEST_MODULE_CALLS.has(name) ? name : undefined;
}

/**
 * Whether `node` is the callee of a call: `vi.mock(…)`, not `vi.mock.call(…)`.
 * @param {any} node
 */
function isCallee(node) {
  return node.parent?.type === 'CallExpression' && node.parent.callee === node;
}

/**
 * Whether `id`, a reference to `vi` or `vitest`, reads a member it names
 * (`vi.fn`, `vi['mock']`) or sits in a type (`typeof vi.fn`).
 * @param {any} id
 */
function readsNamedMember(id) {
  const { parent } = id;
  if (parent?.type === 'MemberExpression') {
    return parent.object === id && propertyName(parent) !== undefined;
  }
  return parent?.type === 'TSTypeQuery' || parent?.type === 'TSQualifiedName';
}

/**
 * Whether a specifier of `import … from 'vitest'` leaves `vi` and `vitest`
 * under their own names: not `* as`, not a default, not `vi as v`.
 * @param {any} specifier
 */
function keepsVitestNames(specifier) {
  if (specifier.type !== 'ImportSpecifier') return false;
  if (specifier.importKind === 'type') return true;
  const imported = specifier.imported.name ?? specifier.imported.value;
  return !VITEST_OBJECTS.has(imported) || specifier.local.name === imported;
}

/** @type {import('eslint').Rule.RuleModule} */
const rule = {
  meta: {
    type: 'problem',
    docs: {
      description: 'Restrict what a custom view in tools/<id>/ui/ may import',
    },
    schema: [],
    messages: {
      notAllowed:
        "'{{source}}' is not allowed here. A custom view imports only {{allowed}}. {{see}}",
      nonLiteral:
        'A custom view imports only string literals, so this check can read them. ' +
        'It may import {{allowed}}. {{see}}',
      glob:
        'A custom view may not use import.meta.glob: it loads files this check cannot see. ' +
        'It may import {{allowed}}. {{see}}',
      jsxImportSource:
        'A custom view may not set @jsxImportSource: the build then imports ' +
        '<source>/jsx-runtime, which this check cannot see. It may import {{allowed}}. {{see}}',
      jsx:
        'A custom view may not use JSX: the build turns it into an import of a JSX runtime ' +
        '(react/jsx-runtime by default), which this check cannot see. ' +
        'It may import {{allowed}}. {{see}}',
      vitestImport:
        "A view's test imports vi and vitest by name and under those names " +
        "(import { vi } from 'vitest'), so this check can find the calls that take a module " +
        '({{calls}}). {{see}}',
      vitestUse:
        "A view's test uses vi and vitest only as vi.<name>, and calls {{calls}} directly, " +
        'so this check can read the module each one takes. {{see}}',
    },
  },
  create(context) {
    const file = posix(context.filename);
    const isTest = TEST_FILE.test(file);
    const allowed = isTest ? ALLOWED_IN_TESTS : ALLOWED;
    const names = [...VITEST_MODULE_CALLS].map((name) => `vi.${name}`);
    const calls = `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;

    /**
     * Reports `node` unless it spells an allowed specifier.
     * @param {any} node
     */
    function check(node) {
      const source = literal(node);
      if (source === undefined) {
        context.report({ node, messageId: 'nonLiteral', data: { allowed, see: SEE } });
      } else if (!isAllowed(file, source)) {
        context.report({ node, messageId: 'notAllowed', data: { source, allowed, see: SEE } });
      } else if (source === 'vitest' && !STATIC_IMPORT.has(node.parent?.type)) {
        // import('vitest'), a re-export and the like hand out vi under any name.
        report(node, 'vitestImport');
      }
    }

    /**
     * Reports a misuse of Vitest in a view's test.
     * @param {any} node
     * @param {'vitestImport' | 'vitestUse'} messageId
     */
    function report(node, messageId) {
      context.report({ node, messageId, data: { calls, see: SEE } });
    }

    return {
      // In a .jsx or .tsx file, a @jsxImportSource comment makes the build
      // import `<source>/jsx-runtime` without any import in the code.
      Program() {
        for (const comment of context.sourceCode.getAllComments()) {
          if (comment.loc && /@jsxImportSource\b/.test(comment.value)) {
            context.report({
              loc: comment.loc,
              messageId: 'jsxImportSource',
              data: { allowed, see: SEE },
            });
          }
        }
      },
      // In a .jsx or .tsx file, the build turns JSX into an import of a JSX
      // runtime that no import in the code names. Once per outermost element.
      /** @param {any} node */
      'JSXElement, JSXFragment'(node) {
        if (context.sourceCode.getAncestors(node).some((a) => JSX.has(a.type))) return;
        context.report({ node, messageId: 'jsx', data: { allowed, see: SEE } });
      },
      // In a test, each read of vi or vitest names a member (vi.fn), so vi
      // never ends up under another name, where its calls would go unseen.
      'Program:exit'() {
        if (!isTest) return;
        for (const scope of context.sourceCode.scopeManager?.scopes ?? []) {
          for (const reference of scope.references) {
            const id = reference.identifier;
            if (VITEST_OBJECTS.has(id.name) && reference.isRead() && !readsNamedMember(id)) {
              report(id, 'vitestUse');
            }
          }
        }
      },
      /** @param {any} node TypeScript's ImportDeclaration, which has an importKind */
      ImportDeclaration(node) {
        check(node.source);
        if (isTest && literal(node.source) === 'vitest' && node.importKind !== 'type') {
          for (const specifier of node.specifiers) {
            if (!keepsVitestNames(specifier)) report(specifier, 'vitestImport');
          }
        }
      },
      ExportNamedDeclaration(node) {
        if (node.source) check(node.source);
      },
      ExportAllDeclaration(node) {
        check(node.source);
      },
      ImportExpression(node) {
        check(node.source);
      },
      CallExpression(node) {
        if (node.callee.type === 'Identifier' && node.callee.name === 'require') {
          check(node.arguments[0] ?? node);
        } else if (isTest && moduleCallName(node.callee)) {
          // vi.mock(import('…')) is checked as an import already.
          const [target] = node.arguments;
          if (target?.type !== 'ImportExpression') check(target ?? node);
        }
      },
      // `const { importActual } = vi` would hide the call from the check
      // above. A pattern can't tell vi from a mock function, so in a test it
      // takes none of these names.
      /** @param {any} node */
      'ObjectPattern > Property'(node) {
        if (!isTest) return;
        const key =
          node.computed || node.key.type !== 'Identifier' ? literal(node.key) : node.key.name;
        if (key !== undefined && VITEST_MODULE_CALLS.has(key)) report(node, 'vitestUse');
      },
      // Vite bundles the file behind `new URL(x, import.meta.url)`, as an
      // asset or a worker. It resolves a bare x through the aliases too
      // ($lib/ipc.ts, @tools/…), so x faces the same check as an import.
      // An absolute URL ignores the base and needs no import.meta.url.
      NewExpression(node) {
        const [target, base] = node.arguments;
        if (node.callee.type !== 'Identifier' || node.callee.name !== 'URL') return;
        if (base?.type !== 'MemberExpression' || !isImportMeta(base.object)) return;
        if (propertyName(base) === 'url') check(target);
      },
      MemberExpression(node) {
        const name = propertyName(node);
        if (isImportMeta(node.object) && typeof name === 'string' && name.startsWith('glob')) {
          context.report({ node, messageId: 'glob', data: { allowed, see: SEE } });
        }
        // In a test, Vitest's calls that take a module are read only to be
        // called: not `vi.importActual.call(…)` or `const f = vi.mock`. A mock
        // function has a `.mock` of its own (fn.mock.calls), so for that name
        // only vi.mock and vitest.mock count.
        const call = isTest ? moduleCallName(node) : undefined;
        if (call && !isCallee(node)) {
          const object = node.object;
          const isVi = object.type === 'Identifier' && VITEST_OBJECTS.has(object.name);
          if (call !== 'mock' || isVi) report(node, 'vitestUse');
        }
      },
      // TypeScript's own forms: `import x = require('…')` and `typeof import('…')`.
      /** @param {any} node */
      TSExternalModuleReference(node) {
        check(node.expression);
      },
      /** @param {any} node */
      TSImportType(node) {
        check(node.source);
      },
    };
  },
};

export default rule;
