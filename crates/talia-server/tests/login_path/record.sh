#!/usr/bin/env bash
# Writes expected.json with upstream's own refreshPathFromLoginShell; see
# record.mjs. The login shell is a script in a temporary folder and HOME is
# empty. Nothing is written into the checkout.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
node="$(command -v node)"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/home"
cd "$TALIA_UPSTREAM/apps/server"
env -i PATH="/usr/bin:/bin" TMPDIR="$tmp" HOME="$tmp/home" \
  "$node" --no-warnings --input-type=module - "$here" "$here/expected.json" "$tmp" < "$here/record.mjs"
