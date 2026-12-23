#!/usr/bin/env bash
# Writes expected.json and expected-definitions.json: what upstream's
# SecretResolver and 1Password driver do on scenarios.json, with `op` here
# standing in for 1Password. Run from anywhere:
#   scripts/heavy crates/talia-secrets/tests/upstream/record.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$TALIA_UPSTREAM/apps/server"
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" HERE="$here" "$node" --no-warnings --input-type=module - < "$here/record.mjs"
