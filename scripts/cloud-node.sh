# shellcheck shell=bash
# Sourced by cloud-setup.sh and cloud-e2e.sh: puts Node 24 or newer
# (package.json's engines) and pnpm on PATH. Some cloud images ship an older
# default node and keep newer ones under /opt/node<major>/bin; the newest of
# those that is 24 or later comes first. pnpm itself pins its own version
# from package.json's packageManager, so any pnpm on PATH will do, and
# corepack provides one when none is there.

# The major version of the node on PATH, or 0 when there is none.
node_major() {
  local major
  major=$(node --version 2> /dev/null | sed -E 's/^v([0-9]+).*/\1/') || true
  echo "${major:-0}"
}

if [ "$(node_major)" -lt 24 ]; then
  for dir in $(printf '%s\n' /opt/node*/bin | sort -V -r); do
    [ -d "$dir" ] || continue
    major=$(basename "$(dirname "$dir")" | sed -E 's/^node([0-9]+)$/\1/')
    if [[ "$major" =~ ^[0-9]+$ ]] && [ "$major" -ge 24 ]; then
      export PATH="$dir:$PATH"
      break
    fi
  done
fi

if [ "$(node_major)" -lt 24 ]; then
  echo "::error::Navaja needs Node 24 or newer (package.json engines), found $(node --version 2> /dev/null || echo none)"
  exit 1
fi

if ! command -v pnpm > /dev/null; then
  # A pnpm elsewhere under /opt still works with this node.
  for dir in /opt/node*/bin; do
    if [ -x "$dir/pnpm" ]; then
      export PATH="$PATH:$dir"
      break
    fi
  done
fi
if ! command -v pnpm > /dev/null; then
  corepack enable pnpm
fi

echo "Node $(node --version), pnpm $(pnpm --version)"
