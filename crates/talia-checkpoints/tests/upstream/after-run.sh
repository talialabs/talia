#!/usr/bin/env bash
# Records what upstream does after a run for the cases of after-run.json into
# after-run.expected.json.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" --no-warnings "$here/after-run.mjs"
