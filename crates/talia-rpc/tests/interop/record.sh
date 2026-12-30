#!/usr/bin/env bash
# Regenerates ../fixtures from upstream's own code. Takes about two minutes,
# most of it waiting for heartbeats. Upstream's modules run with a temporary
# HOME, and nothing is written to the upstream checkout.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
cd "$here"
env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" \
  node --import ./register.mjs record.mjs
./window.sh
