#!/usr/bin/env bash
# Records into expected/ what upstream's purge, attachment reads and
# maintenance answer. The
# script goes to Node on stdin with upstream's server package as the working
# directory, so nothing is written into the checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
cd "$TALIA_UPSTREAM/apps/server"
for name in purge prune; do
  env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TZ=UTC \
    node --no-warnings --input-type=module - "$here/expected/$name.json" < "$here/$name.mjs"
done
# The redesign's usage carried into a turn: its sources are read from $TALIA_REDESIGN.
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TZ=UTC \
  TALIA_UPSTREAM="$TALIA_UPSTREAM" TALIA_REDESIGN="${TALIA_REDESIGN:-$HOME/code/t3code-base}" \
  node --no-warnings "$here/carry.mjs"
