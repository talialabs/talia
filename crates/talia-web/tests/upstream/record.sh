#!/usr/bin/env bash
# Records upstream's answers into expected/. Upstream's server and modules run
# on a throwaway home; nothing is written to the upstream checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/static.mjs"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/dev.mjs"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/server.mjs"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/functions.mjs"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/mcp-app.mjs"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/files.mjs"
(
  cd "$TALIA_UPSTREAM/apps/server"
  env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TMPDIR="$home" \
    "$node" --no-warnings --input-type=module - "$here/intake-cases.json" \
    "$here/expected/intake.json" <"$here/intake.mjs"
  env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TMPDIR="$home" \
    "$node" --no-warnings --input-type=module - "$here/app-icons-cases.json" \
    "$here/expected/app-icons.json" <"$here/app-icons.mjs"
)
