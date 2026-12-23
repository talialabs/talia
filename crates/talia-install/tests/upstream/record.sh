#!/usr/bin/env bash
# Records upstream's answers into expected/. Upstream's server runs on a
# throwaway home; nothing is written to the upstream checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS node "$here/record.mjs"

# Upstream's installation of its own Codex, with packages the script makes into
# fixtures/ and serves itself.
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TMPDIR="$home" node "$here/codex.mjs"
