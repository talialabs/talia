#!/usr/bin/env bash
# Records upstream's DelegateLaunches into launches.json. Run from anywhere. The
# script goes to Node on stdin, so that imports resolve in upstream's server
# package.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
cd "$TALIA_UPSTREAM/apps/server"
env -u XDG_RUNTIME_DIR HOME="$home" TALIA_OUT="$home/launches.json" TZ=UTC \
  node --input-type=module - < "$here/launches.mjs"
mv "$home/launches.json" "$here/launches.json"
HOME="$home" node "$here/limited.mjs"
