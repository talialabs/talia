#!/usr/bin/env bash
# Writes expected/ again from the pinned upstream checkout; history.json from
# the merged tree with the redesign's additions, at $TALIA_REDESIGN.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
redesign=${TALIA_REDESIGN:-$HOME/code/t3code-base}
for name in history output; do
    tree=$TALIA_UPSTREAM
    [ "$name" = history ] && tree=$redesign
    cd "$tree/apps/server"
    node --input-type=module - <"$here/$name.mjs" >"$here/expected/$name.json.new"
    mv "$here/expected/$name.json.new" "$here/expected/$name.json"
done
