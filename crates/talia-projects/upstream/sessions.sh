#!/usr/bin/env bash
# Regenerates tests/fixtures/sessions.json from upstream's real server, which
# runs with a private HOME. Needs the upstream checkout; `cargo test` does not.
# The port can be given as the first argument.
set -eo pipefail
cd "$(dirname "$0")/../../.."
. scripts/upstream-env.sh
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
# env -i also leaves out XDG_RUNTIME_DIR, with which the server would change
# systemd slices that an installed T3 Code shares.
env -i PATH="$PATH" HOME="$tmp/home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  node crates/talia-projects/upstream/sessions.mjs "$tmp" "${1:-43941}" || {
  tail -40 "$tmp/server.log" >&2
  exit 1
}
