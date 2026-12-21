#!/usr/bin/env bash
# Regenerates tests/fixtures from upstream's own code. Needs the upstream
# checkout (scripts/setup-upstream.sh); `cargo test` does not.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
here=crates/talia-claude-cli/tests/oracle
# A private HOME, so that nothing the SDK does can touch the real one.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for script in "$here"/*.mjs; do
  env -i PATH="$PATH" HOME="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" node "$script"
done
