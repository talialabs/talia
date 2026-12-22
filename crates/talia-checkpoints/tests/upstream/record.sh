#!/usr/bin/env bash
# Writes expected/<case>.json: what upstream's checkpoint services answer and
# store for each case of cases.mjs. Run from anywhere:
#   crates/talia-checkpoints/tests/upstream/record.sh [part of a case name]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$here/expected"
# The script goes to Node on stdin with upstream's server package as the working
# directory: imports resolve there and nothing is written into the checkout.
cd "$TALIA_UPSTREAM/apps/server"
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" "$node" --no-warnings --input-type=module - \
  "$here" "$@" < "$here/record.mjs"
