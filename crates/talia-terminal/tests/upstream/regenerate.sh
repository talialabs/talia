#!/usr/bin/env bash
# Writes expected/ again from the pinned upstream checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
cd "$TALIA_UPSTREAM/apps/server"
for name in history output; do
    node --input-type=module - <"$here/$name.mjs" >"$here/expected/$name.json.new"
    mv "$here/expected/$name.json.new" "$here/expected/$name.json"
done
