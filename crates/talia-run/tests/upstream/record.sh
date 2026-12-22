#!/usr/bin/env bash
# Records upstream's answers into run.json and rewind.json. Run from anywhere. The script goes
# to Node on stdin, so that imports resolve in upstream's server package.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
cd "$TALIA_UPSTREAM/apps/server"
env -u XDG_RUNTIME_DIR HOME="$home" TALIA_OUT="$home/run.json" TZ=UTC \
  node --input-type=module - < "$here/run.mjs"
mv "$home/run.json" "$here/run.json"
env -u XDG_RUNTIME_DIR HOME="$home" TALIA_OUT="$home/rewind.json" \
  node --input-type=module - < "$here/rewind.mjs"
mv "$home/rewind.json" "$here/rewind.json"
