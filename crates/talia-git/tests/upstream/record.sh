#!/usr/bin/env bash
# Records upstream's answers to the cases into expected/. Run from anywhere:
#   crates/talia-git/tests/upstream/record.sh [case-name-substring]
# The answers come from the merged tree with the redesign's additions
# (docs/upstream/redesign-delta.md), at $TALIA_REDESIGN.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" TALIA_UPSTREAM="${TALIA_REDESIGN:-$HOME/code/t3code-base}" "$node" "$here/record.mjs" "$@"
