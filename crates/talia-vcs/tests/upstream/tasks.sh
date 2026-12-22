#!/usr/bin/env bash
# Records upstream's task folders over tasks.json into tasks.expected.json.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" --no-warnings "$here/tasks.mjs"
