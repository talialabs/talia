#!/usr/bin/env bash
# Writes expected/prepare.json: what upstream's TriageService answers, and how it
# names the client and the session folder, for cases.json. Run from anywhere:
#   crates/talia-triage/tests/upstream/record.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$here/expected"
cd "$TALIA_UPSTREAM/apps/server"
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" "$node" --no-warnings --input-type=module - \
  "$here" "$tmp" < "$here/record.mjs"
