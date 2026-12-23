#!/usr/bin/env bash
# Regenerates tests/fixtures/upstream-config.json and data/ from upstream's real
# server, and tests/fixtures/interval.json (with the drivers' rules in
# talia-codex and talia-opencode) from its periodic check, and
# tests/fixtures/settings-change.json from its server over changed settings.
# Needs the upstream checkout (scripts/setup-upstream.sh); `cargo test` does
# not. Takes about a minute. The port can be given as the first argument.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
here=crates/talia-providers/tests/oracle
python3 -I crates/talia-providers/tests/fixtures/make-scenarios.py
tmp=$(cd "$(mktemp -d)" && pwd -P)
# Scripted CLIs that never answer run in process groups of their own.
trap 'pkill -KILL -f "$tmp/cases/" 2>/dev/null || true; rm -rf "$tmp"' EXIT
# env -i: a private HOME, and no XDG_RUNTIME_DIR, with which the server would
# change systemd slices that an installed T3 Code shares.
env -i PATH="$PATH" HOME="$tmp/home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  node "$here/server-config.mjs" "$tmp" "${1:-43931}" || {
  tail -40 "$tmp/server.log" >&2
  exit 1
}
env -i PATH="$PATH" HOME="$tmp/home" TALIA_UPSTREAM="$TALIA_UPSTREAM" node "$here/interval.mjs"
mkdir -p "$tmp/changes"
env -i PATH="$PATH" HOME="$tmp/changes" TMPDIR="$tmp/changes" TALIA_UPSTREAM="$TALIA_UPSTREAM" node "$here/settings-change.mjs"
