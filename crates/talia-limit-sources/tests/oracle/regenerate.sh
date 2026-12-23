#!/usr/bin/env bash
# Regenerates tests/fixtures/sources.json from upstream's real server, which
# runs with a private HOME, and tests/fixtures/resets.json from upstream's own
# function. Needs the upstream checkout; `cargo test` does not.
# The port can be given as the first argument; the one after it is used too.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
env -i PATH="$PATH" HOME="$tmp/home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  node crates/talia-limit-sources/tests/oracle/resets.mjs
# env -i also leaves out XDG_RUNTIME_DIR, with which the server would change
# systemd slices that an installed T3 Code shares.
env -i PATH="$PATH" HOME="$tmp/home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  node crates/talia-limit-sources/tests/oracle/sources.mjs "$tmp" "${1:-43961}" "$((${1:-43961} + 1))" || {
  tail -40 "$tmp/server.log" >&2
  exit 1
}
