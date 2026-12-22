#!/usr/bin/env bash
# Writes the expectations of the tests again, from the pinned upstream checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/home"
record() {
  (
    cd "$TALIA_UPSTREAM/apps/server"
    env -u XDG_RUNTIME_DIR TMPDIR="$tmp" HOME="$tmp/home" TZ=UTC \
      node --no-warnings --input-type=module - "$tmp/$1.json" <"$here/$1.mjs"
  )
  mv "$tmp/$1.json" "$here/../$1.json"
}
record schedule
record tasks
record runs
record recovery
record webhook
