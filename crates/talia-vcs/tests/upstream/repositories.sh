#!/usr/bin/env bash
# Records upstream's answers to repositories.json into repositories.expected.json.
# "below its task folder" is a race in upstream, which gives `ui` the source
# many/ui or many/web/ui. talia always says the latter, which is where it is:
# record again until git shows no change there.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" --no-warnings "$here/repositories.mjs"
