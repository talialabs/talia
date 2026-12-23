#!/usr/bin/env bash
# Records into expected/ what upstream's storage cleanup leaves. The
# script goes to Node on stdin with upstream's server package as the working
# directory, so nothing is written into the checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
cd "$TALIA_UPSTREAM/apps/server"
for name in ${1:-snapshots folders logs recorded}; do
  if [ "$name" = recorded ]; then
    # A whole server and the scripted agent of parity/, in a sandbox of its own.
    env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TZ=UTC \
      node --no-warnings "$here/recorded.mjs" "$here/expected/recorded"
    continue
  fi
  env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TZ=UTC \
    node --no-warnings --input-type=module - "$here/expected/$name.json" < "$here/$name.mjs"
done
