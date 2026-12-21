#!/usr/bin/env bash
# Drives the Rust engine with upstream's own client code under Node, over a
# real socket. Needs the upstream checkout (scripts/setup-upstream.sh).
#
#   crates/talia-rpc/tests/interop/run-live.sh
#
# client.mjs runs effect's RpcClient against upstream's route and against
# talia's, and the reports must match. session-client.mjs runs upstream's
# RpcSession, which the web UI connects with, against talia's.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
# shellcheck source=/dev/null
. "$root/scripts/upstream-env.sh"

tmp=$(mktemp -d)
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  rm -rf "$tmp"
}
trap cleanup EXIT
export HOME="$tmp/home"
mkdir -p "$HOME"
unset XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS

# The build needs the real home for the toolchain.
env HOME="$(getent passwd "$(id -u)" | cut -d: -f6)" \
  "$root/scripts/heavy" cargo build --quiet --manifest-path "$root/Cargo.toml" \
  -p talia-rpc --example interop_server
server="${CARGO_TARGET_DIR:-$root/target}/debug/examples/interop_server"

cd "$here"
# Upstream writes the session's config, then both servers are started.
node --import ./register.mjs session-client.mjs --write-config "$tmp/server-config.json"

# The server stops when its input closes, so it gets one that stays open.
mkfifo "$tmp/stdin" "$tmp/port"
"$server" "$tmp/server-config.json" <"$tmp/stdin" >"$tmp/port" &
pids+=($!)
exec 3>"$tmp/stdin"
read -r talia_port <"$tmp/port"

node --import ./register.mjs reference-server.mjs >"$tmp/reference.log" &
pids+=($!)
for _ in $(seq 200); do
  grep -q LISTENING "$tmp/reference.log" && break
  sleep 0.1
done
reference_port=$(sed -n 's/^LISTENING //p' "$tmp/reference.log")

for query in "" "&frameParts=1&ackWindow=4"; do
  echo "client.mjs, query '$query':"
  node --import ./register.mjs client.mjs "$reference_port" "$query" >"$tmp/upstream.json"
  node --import ./register.mjs client.mjs "$talia_port" "$query" >"$tmp/talia.json"
  diff -u "$tmp/upstream.json" "$tmp/talia.json"
  echo "  upstream and talia agree"
done

echo "session-client.mjs:"
node --import ./register.mjs session-client.mjs "$talia_port" "$tmp/server-config.json"
exec 3>&-
