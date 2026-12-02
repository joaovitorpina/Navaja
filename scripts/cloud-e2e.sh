#!/usr/bin/env bash
# Runs the end-to-end suite on a virtual screen in a Linux cloud session, as
# ci.yml's Linux step runs it (dbus-run-session, xvfb-run, the strace network
# guard), and leaves the screenshots the specs take in
# app/e2e/output/screenshots/. Look at them before calling a change done.
# Run scripts/cloud-setup.sh first; it makes the end-to-end build.
#
# Navaja refuses to start as root, so when this runs as root it runs the
# suite again as the navaja-e2e user that cloud-setup.sh created. That user
# needs to read the checkout and write app/e2e/output/, so the script makes
# the checkout world-readable (a+rX, nothing executable is added) and the
# folders above it searchable. That is meant for a throwaway cloud session,
# not for a checkout on your own machine, where you run the suite as
# yourself (roadmap §2, local commands).
#
# Usage, from anywhere in the repository; extra arguments go to wdio:
#   bash scripts/cloud-e2e.sh
#   bash scripts/cloud-e2e.sh --spec e2e/specs/uuid.e2e.ts   (relative to app/)
#     (a spec run alone skips the strace guard, which covers the whole suite)
set -euo pipefail

# Not git rev-parse: as the other user, git refuses a checkout root owns.
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo"

E2E_USER=navaja-e2e

if [ "$(id -u)" -eq 0 ]; then
  if ! id "$E2E_USER" > /dev/null 2>&1; then
    echo "::error::no user $E2E_USER; run scripts/cloud-setup.sh first"
    exit 1
  fi
  chmod -R a+rX "$repo"
  dir="$repo"
  while [ "$dir" != / ]; do
    dir="$(dirname "$dir")"
    chmod o+x "$dir"
  done
  mkdir -p app/e2e/output
  chown -R "$E2E_USER" app/e2e/output
  # pnpm only runs scripts here, and setup already installed everything, so
  # it checks no installs before the run (the user can't write node_modules).
  exec runuser -u "$E2E_USER" -- env -i \
    HOME="/home/$E2E_USER" \
    PATH="$PATH" \
    LANG="${LANG:-C.UTF-8}" \
    npm_config_verify_deps_before_run=false \
    bash "$repo/scripts/cloud-e2e.sh" "$@"
fi

# shellcheck source=scripts/cloud-node.sh
source scripts/cloud-node.sh

export WEBKIT_DISABLE_DMABUF_RENDERER=1
screen="-screen 0 1280x800x24"
status=0
if [ "$#" -eq 0 ]; then
  dbus-run-session -- xvfb-run -a -s "$screen" bash app/e2e/strace-guard.sh || status=$?
else
  dbus-run-session -- xvfb-run -a -s "$screen" pnpm --dir app exec wdio run e2e/wdio.conf.ts "$@" || status=$?
fi

shots="app/e2e/output/screenshots"
if compgen -G "$shots/*.png" > /dev/null; then
  echo "Screenshots in $repo/$shots:"
  ls -1 "$shots"
else
  echo "No screenshots in $repo/$shots."
fi
exit "$status"
