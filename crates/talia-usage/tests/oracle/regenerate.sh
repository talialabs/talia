#!/usr/bin/env bash
# Regenerates tests/fixtures/*.json from upstream's real server, which
# runs with a private HOME. Needs the upstream checkout; `cargo test` does not.
# The port can be given as the first argument, and after it which scripts.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
# env -i also leaves out XDG_RUNTIME_DIR, with which the server would change
# systemd slices that an installed T3 Code shares.
record() {
  mkdir "$tmp/$1"
  env -i PATH="$PATH" HOME="$tmp/$1/home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
    node "crates/talia-usage/tests/oracle/$1.mjs" "$tmp/$1" "$2" || {
    tail -40 "$tmp/$1/server.log" >&2
    exit 1
  }
}
# Scripts given as further arguments, else all of them.
for script in "${@:2}"; do record "$script" "${1:-43951}"; done
if [ $# -lt 2 ]; then
  record usage "${1:-43951}"
  record first-look "${1:-43951}"
fi
