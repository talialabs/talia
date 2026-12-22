#!/usr/bin/env bash
# Writes the expectations of the tests again, from the pinned upstream checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/home"
(
  cd "$TALIA_UPSTREAM/apps/server"
  env -u XDG_RUNTIME_DIR TMPDIR="$tmp" HOME="$tmp/home" \
    node --no-warnings --input-type=module - "$tmp/launch.json" "$here/scenarios.mjs" <"$here/launch.mjs"
)
mv "$tmp/launch.json" "$here/../launch.json"
"$here/../../../../tools/upstream-decide/run.sh" "$here/prepared.mjs" "$here/../prepared"
