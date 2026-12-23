#!/usr/bin/env bash
# Regenerates data/*.json and tests/fixtures from upstream's own code. Needs the
# upstream checkout (scripts/setup-upstream.sh); `cargo test` does not.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
here=crates/talia-kiro/tests/oracle
# A private HOME, so that nothing upstream's code does can touch the real one.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" node "$here/kiro.mjs"
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" node "$here/subagents.mjs"
