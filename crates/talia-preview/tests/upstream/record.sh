#!/usr/bin/env bash
# Records what upstream's own code makes of the same input, for `cargo test`.
#
# Usage: record.sh
#
# Writes ../fixtures/*.json, and that of talia-pages. It only reads the upstream checkout.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../../.." && pwd)"
. "$root/scripts/upstream-env.sh"

home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
pages="$root/crates/talia-pages/tests/upstream/render.record.ts"
for script in "$here"/*.record.ts "$pages"; do
  env HOME="$home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
    PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}" \
    node "$script" "$(dirname "$script")/../fixtures"
done
