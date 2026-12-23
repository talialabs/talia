#!/usr/bin/env bash
# Regenerates data/ and tests/fixtures from upstream's own code. Needs the
# upstream checkout (scripts/setup-upstream.sh); `cargo test` does not.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
here=crates/talia-muse/tests/oracle
# A private HOME, so that nothing upstream's code does can touch the real one.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for script in data rules; do
  [ -f "$here/$script.mjs" ] || continue
  env -i PATH="$PATH" HOME="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" node "$here/$script.mjs"
done
