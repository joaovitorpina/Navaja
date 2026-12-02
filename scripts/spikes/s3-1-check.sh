#!/usr/bin/env bash
# Spike S3.1 (docs/spikes.md): runs the timing spec that s3-1-probe.sh wrote
# against a release build with the end-to-end features, then judges the
# numbers against the PASS in docs/spikes.md.
#
# Usage, from anywhere in the repository, after s3-1-probe.sh create and
#   pnpm tauri build --no-bundle --features e2e --config src-tauri/e2e.conf.json   (in app/)
#   bash scripts/spikes/s3-1-check.sh run       # the spec; writes app/e2e/output/s3-1.json
#   bash scripts/spikes/s3-1-check.sh verdict   # a table per check, to $GITHUB_STEP_SUMMARY when set; exit 1 on FAIL
set -euo pipefail

# Not git rev-parse: a cloud session runs this as another user, and git
# refuses a checkout that user does not own (scripts/cloud-e2e.sh).
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

SPEC=app/e2e/spikes/s3-1.e2e.ts
RESULT=app/e2e/output/s3-1.json

fail() {
  echo "::error::s3-1-check: $*"
  exit 1
}

run() {
  local exe=target/release/navaja
  [ -f "$SPEC" ] || fail "run: no $SPEC; run s3-1-probe.sh create first"
  case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) exe=$exe.exe ;; esac
  [ -f "$exe" ] || fail "run: no $exe; build it first (see the top of $0)"
  rm -f "$RESULT"
  # wdio resolves a relative --spec from the config's folder, so the path is
  # absolute, in the OS's own form. The spec's tests take minutes each.
  local spec exe_path
  spec=$(node -p "require('path').resolve(process.argv[1])" "$SPEC")
  exe_path=$(node -p "require('path').resolve(process.argv[1])" "$exe")
  local args=(--dir app exec wdio run e2e/wdio.conf.ts --spec "$spec" --mochaOpts.timeout 1800000)
  if [ "$(uname -s)" = Linux ]; then
    # 1280x800 rather than xvfb-run's 640x480 default, so the editor shows as
    # many lines as on a small laptop screen.
    NAVAJA_E2E_BINARY=$exe_path WEBKIT_DISABLE_DMABUF_RENDERER=1 \
      dbus-run-session -- xvfb-run -a -s '-screen 0 1280x800x24' pnpm "${args[@]}"
  else
    NAVAJA_E2E_BINARY=$exe_path pnpm "${args[@]}"
  fi
  [ -f "$RESULT" ] || fail "run: the spec wrote no $RESULT"
}

verdict() {
  [ -f "$RESULT" ] || fail "verdict: no $RESULT; run first"
  node - "$RESULT" <<'EOF'
const { readFileSync, appendFileSync } = require('node:fs');
const result = JSON.parse(readFileSync(process.argv[2], 'utf8'));
const lines = [];
let failed = false;
const verdict = (ok) => {
  if (!ok) failed = true;
  return ok ? 'PASS' : 'FAIL';
};

lines.push(`### S3.1 IPC and editor: ${process.env.RUNNER_OS_LABEL || process.platform}`, '');
lines.push(`Webview: ${result.environment?.userAgent ?? 'unknown'}`, '');
lines.push('| run_tool | MiB | median ms | min | max | decode median | PASS (20 MiB, median ≤ 300 ms) |');
lines.push('|---|---|---|---|---|---|---|');
for (const r of result.ipc) {
  const gate = r.mib === 20 ? verdict(r.total.median <= 300) : '';
  lines.push(`| ${r.direction} | ${r.mib} | ${r.total.median} | ${r.total.min} | ${r.total.max} | ${r.decode.median} | ${gate} |`);
}
lines.push('', '| Raw IPC (the fallback, no PASS) | MiB | median ms | min | max | decode median |');
lines.push('|---|---|---|---|---|---|');
for (const r of result.raw ?? []) {
  lines.push(`| ${r.direction} | ${r.mib} | ${r.total.median} | ${r.total.min} | ${r.total.max} | ${r.decode.median} |`);
}
const rust = {};
for (const { action, ms } of result.rust ?? []) (rust[action] ??= []).push(ms);
lines.push('', `Rust's own durations (log lines, ms, in order): sink ${JSON.stringify(rust.sink ?? [])}; source ${JSON.stringify(rust.source ?? [])}`, '');
lines.push('| Editor | MiB | first frame ms | keystroke p95 | median | max | painted p95 | PASS (p95 ≤ 50 ms) |');
lines.push('|---|---|---|---|---|---|---|---|');
for (const e of result.editor) {
  const gated = (e.mib === 1 && e.language === 'json') || (e.mib === 10 && e.language === 'plain');
  const gate = gated ? verdict(e.keystroke.p95 <= 50) : '';
  lines.push(`| ${e.language} | ${e.mib} | ${e.firstFrame} | ${e.keystroke.p95} | ${e.keystroke.median} | ${e.keystroke.max} | ${e.keystrokePainted.p95} | ${gate} |`);
}
const gates = result.ipc.filter((r) => r.mib === 20).length + 2;
if (result.ipc.filter((r) => r.mib === 20).length !== 2 || result.editor.length < 2) {
  failed = true;
  lines.push('', `Missing measurements: expected ${gates} gated rows.`);
}
const text = lines.join('\n') + '\n';
process.stdout.write(text);
if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, text);
process.exit(failed ? 1 : 0);
EOF
}

case "${1:-}" in
  run) run ;;
  verdict) verdict ;;
  *)
    echo "usage: $0 run|verdict" >&2
    exit 2
    ;;
esac
