#!/usr/bin/env bash
# Regenerates expected.json from upstream's own code. Needs the upstream
# checkout (scripts/setup-upstream.sh); `cargo test` does not. No real
# `tailscale` is run: the scripted one of the tests stands in front on PATH.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../../../../scripts/upstream-env.sh"
# A private HOME, so that nothing upstream's code does can touch the real one.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  node --no-warnings "$here/record.mjs"
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  node --no-warnings "$here/policy.mjs"
