#!/usr/bin/env bash
# Writes the expectations of the tests again, from the pinned upstream checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
cd "$TALIA_UPSTREAM/apps/server"
for name in texts database worker; do
    node --input-type=module - <"$here/$name.mjs" >"$here/../$name.json.new"
    mv "$here/../$name.json.new" "$here/../$name.json"
done
