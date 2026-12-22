#!/usr/bin/env bash
# Records the commands upstream's WorktreeBranchSync sends for the branches of
# branch-sync.json into branch-sync.expected.json.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" --no-warnings "$here/branch-sync.mjs"
