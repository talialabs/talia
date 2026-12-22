#!/usr/bin/env bash
# Regenerates tests/fixtures/: calls.json from upstream's real server, which
# runs with a private HOME and its analytics off, and the other files from
# upstream's own functions. Needs the upstream checkout; `cargo test` does not.
# Nothing goes over the network. The server's port can be given as the first
# argument.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
fixtures="$PWD/crates/talia-telemetry/tests/fixtures"
node=$(command -v node)
# On stdin with upstream's server package as the working directory: imports
# resolve there and nothing is written into the checkout.
oracle() {
  (cd "$TALIA_UPSTREAM/apps/server" && env -i PATH="$PATH" HOME="$tmp/home" "$node" --no-warnings \
    --input-type=module - "$fixtures/$2" <"$OLDPWD/crates/talia-telemetry/tests/oracle/$1")
}
oracle monitor.mjs monitor.json.zst
oracle signal.mjs signal.json
oracle otlp.mjs otlp.json
oracle npm.mjs npm.json
oracle generators.mjs generators.json
oracle writing.mjs writing.json
# env -i also leaves out XDG_RUNTIME_DIR, with which the server would change
# systemd slices that an installed T3 Code shares.
env -i PATH="$PATH" HOME="$tmp/home" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  node crates/talia-telemetry/tests/oracle/calls.mjs "$tmp" "${1:-43957}" || {
  tail -40 "$tmp/server.log" >&2
  exit 1
}
