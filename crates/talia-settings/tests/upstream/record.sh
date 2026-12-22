#!/usr/bin/env bash
# Records what upstream's own settings and keybindings services make of the
# files of cases.mjs into expected/. Run from anywhere:
#   crates/talia-settings/tests/upstream/record.sh [case-name-substring]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
env -i PATH="$PATH" HOME="$root" TMPDIR="$root" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  NODE_COMPILE_CACHE="$NODE_COMPILE_CACHE" "$node" "$here/record.mjs" "$@"
