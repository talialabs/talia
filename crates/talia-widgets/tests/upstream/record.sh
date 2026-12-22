#!/usr/bin/env bash
# Writes expected/<case>.json: what upstream's HomeWidgetService answers and
# stores for each case of cases.json. Run from anywhere:
#   crates/talia-widgets/tests/upstream/record.sh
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
  "$here" < "$here/record.mjs"
