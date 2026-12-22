#!/usr/bin/env bash
# Records upstream's answers to repositories.json into repositories.expected.json.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" --no-warnings "$here/repositories.mjs"
