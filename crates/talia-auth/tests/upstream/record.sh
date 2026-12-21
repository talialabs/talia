#!/usr/bin/env bash
# Records upstream's answers to the requests of cases.mjs into expected/, and
# its scope table into expected/scopes.json. Run from anywhere:
#   crates/talia-auth/tests/upstream/record.sh [case-name-substring]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
env -i PATH="$PATH" HOME="$root" TMPDIR="$root" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" "$here/record.mjs" "$@"
