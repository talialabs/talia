#!/usr/bin/env bash
# Records again what upstream does with the scenarios:
#   crates/talia-session-effects/tests/upstream/record.sh
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
# Upstream's modules must not find the state of an installed server.
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
env -u XDG_RUNTIME_DIR HOME="$home" T3CODE_HOME="$home/t3" node "$here/record.mjs"
