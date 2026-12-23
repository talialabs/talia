#!/usr/bin/env bash
# Records which template upstream's providers take into ../templates.json.
# Run from anywhere: crates/talia-git-actions/tests/upstream/templates.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" HOME=/nonexistent TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" "$here/templates.mjs"
