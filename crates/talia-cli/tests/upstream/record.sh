#!/usr/bin/env bash
# Regenerates expected.json from upstream's own code. Needs the upstream
# checkout (scripts/setup-upstream.sh); `cargo test` does not.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../../../../scripts/upstream-env.sh"
# A private HOME, so that nothing upstream's code does can touch the real one.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
env -i PATH="$PATH" HOME="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" node "$here/record.mjs"
