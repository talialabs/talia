#!/usr/bin/env bash
# Writes expected/checkout_cache.json from upstream's code (checkout_cache.mjs).
# Run from anywhere: crates/talia-git/tests/upstream/checkout_cache.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# The script goes to Node on stdin with upstream's server package as the working
# directory: imports resolve there and nothing is written into the checkout.
cd "$TALIA_UPSTREAM/apps/server"
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" "$node" --no-warnings --input-type=module - \
  "$here/expected/checkout_cache.json" < "$here/checkout_cache.mjs"
