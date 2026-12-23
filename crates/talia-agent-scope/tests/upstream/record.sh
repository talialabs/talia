#!/usr/bin/env bash
# Writes tests/expected/scopes.json with upstream's own agentScope.ts; see
# record.mjs. No systemd takes part: both programs are scripts in a temporary
# folder, and PATH holds nothing else. Nothing is written into the checkout.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
node="$(command -v node)"
out="$(realpath "$here/../expected")"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/home" "$tmp/empty"
cd "$TALIA_UPSTREAM/apps/server"
env -i PATH="$tmp/empty" TMPDIR="$tmp" HOME="$tmp/home" \
  "$node" --no-warnings --input-type=module - "$here" "$out/scopes.json" "$tmp" < "$here/record.mjs"
