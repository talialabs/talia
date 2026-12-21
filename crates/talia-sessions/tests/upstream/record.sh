#!/usr/bin/env bash
# Writes expected.json, what upstream's session manager stores in each case of
# cases.mjs, and the capabilities of its fake adapter. Run from anywhere:
#   crates/talia-sessions/tests/upstream/record.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
# The fake adapter reports its working directory as the session's.
cd /
env -i PATH="$PATH" HOME="$home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" "$here/record.mjs" "$home"
cp "$home/expected.json" "$home/capabilities.json" "$here/"
