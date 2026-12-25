#!/usr/bin/env bash
# Records upstream's answers to the account service into expected/. Run from
# anywhere: crates/talia-connect/tests/upstream/record.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
env -i PATH="$PATH" HOME="$root" TMPDIR="$root" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" "$here/record.mjs" "$@"
