#!/usr/bin/env bash
# Prepares a fresh Linux cloud session (Ubuntu 24.04, such as a Claude Code
# cloud session) to build Navaja and run it on a virtual screen, so a change
# can be checked by running the app and looking at it, not only by tests.
# Then run scripts/cloud-e2e.sh.
#
# What it does, in order:
# 1. Installs the system packages that ci.yml's Linux step installs (keep the
#    two lists the same), with sudo when not root.
# 2. Finds Node 24 or newer (package.json's engines), and pnpm.
# 3. Installs the pinned Rust toolchain (rust-toolchain.toml).
# 4. pnpm install --frozen-lockfile, then the end-to-end build that ci.yml
#    makes: --debug --no-bundle --features e2e --config src-tauri/e2e.conf.json,
#    with VITE_NAVAJA_E2E=1 (app/src/main.ts).
# 5. When run as root, creates the user that cloud-e2e.sh runs the app as:
#    Navaja refuses to start as root (app/src-tauri/src/args.rs), and
#    --allow-root would put a warning banner over every screenshot.
#
# Usage, from anywhere in the repository:
#   bash scripts/cloud-setup.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

E2E_USER=navaja-e2e

sudo_if_needed() {
  if [ "$(id -u)" -eq 0 ]; then "$@"; else sudo "$@"; fi
}

echo "==> System packages (the list in ci.yml's Linux step)"
sudo_if_needed apt-get update
sudo_if_needed env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
  build-essential file libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  librsvg2-dev libxdo-dev libssl-dev xvfb dbus strace

# shellcheck source=scripts/cloud-node.sh
source scripts/cloud-node.sh

echo "==> Rust toolchain (rust-toolchain.toml)"
rustup toolchain install

echo "==> JavaScript packages"
pnpm install --frozen-lockfile

echo "==> End-to-end build (as ci.yml builds it)"
(cd app && VITE_NAVAJA_E2E=1 pnpm tauri build --debug --no-bundle --features e2e --config src-tauri/e2e.conf.json)

if [ "$(id -u)" -eq 0 ]; then
  if ! id "$E2E_USER" > /dev/null 2>&1; then
    echo "==> User $E2E_USER, which runs the app (it refuses root)"
    useradd --create-home --shell /bin/bash "$E2E_USER"
  fi
  # pnpm switches to the version packageManager pins, which it downloaded for
  # root above. The other user gets a copy, since it may have no network.
  version=$(sed -nE 's/.*"packageManager": *"pnpm@([^"]+)".*/\1/p' package.json)
  tool="${XDG_DATA_HOME:-$HOME/.local/share}/pnpm/.tools/pnpm/$version"
  if [ -d "$tool" ]; then
    echo "==> pnpm $version for $E2E_USER"
    target="/home/$E2E_USER/.local/share/pnpm/.tools/pnpm/$version"
    rm -rf "$target"
    mkdir -p "$target"
    cp -a "$(readlink -f "$tool")/." "$target"
    chown -R "$E2E_USER:" "/home/$E2E_USER/.local"
  fi
fi

echo "Ready. Run: bash scripts/cloud-e2e.sh"
