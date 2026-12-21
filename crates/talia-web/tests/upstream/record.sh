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
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/server.mjs"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" "$node" "$here/functions.mjs"
