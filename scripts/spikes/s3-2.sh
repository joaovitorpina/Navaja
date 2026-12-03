#!/usr/bin/env bash
# S3.2 (#62), JSON at scale: runs scripts/spikes/s3-2-harness.rs over
# tools/json/format.rs in release mode. The harness goes into the checkout as
# tools/json/s3_2.rs, with one `mod s3_2;` line added to tools/json/mod.rs,
# and both are put back on exit; nothing commits them.
#
# Usage: scripts/spikes/s3-2.sh /absolute/path/OUT.tsv
# Prints a Markdown table and writes one tab-separated line per row to
# OUT.tsv. The path goes to the harness as it is, so on Windows it can be
# $RUNNER_TEMP's own form.
set -euo pipefail

out=${1:?usage: s3-2.sh /absolute/path/OUT.tsv}
cd "$(git rev-parse --show-toplevel)"

restore() {
  git checkout -- tools/json/mod.rs
  rm -f tools/json/s3_2.rs
}
trap restore EXIT

cp scripts/spikes/s3-2-harness.rs tools/json/s3_2.rs
printf '\n#[cfg(test)]\nmod s3_2;\n' >> tools/json/mod.rs

S3_2_OUT="$out" cargo test --release --locked -p navaja-tools --lib \
  json::s3_2::s3_2 -- --exact --nocapture
