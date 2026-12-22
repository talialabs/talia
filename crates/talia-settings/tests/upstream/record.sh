#!/usr/bin/env bash
# Records what upstream's own settings and keybindings services make of the
# files of cases.mjs into expected/ (keybindings: see record-keybindings.mjs).
# Run from anywhere:
#   crates/talia-settings/tests/upstream/record.sh [case-name-substring]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
record() {
  env -i PATH="$PATH" HOME="$root" TMPDIR="$root" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
    NODE_COMPILE_CACHE="$NODE_COMPILE_CACHE" "$node" "$@"
}
record "$here/record.mjs" "$@"
record "$here/record-keybindings.mjs"
