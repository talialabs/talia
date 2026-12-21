#!/usr/bin/env bash
# Boots upstream's whole server, with a private HOME, data directory and
# working directory and telemetry off, and runs check-real-server.mjs against
# it. Nothing is written to the upstream checkout.
#
# XDG_RUNTIME_DIR is unset for the server: with it, upstream's server sets
# limits on systemd slices that every server of the same user shares.
#
#   crates/talia-rpc/tests/interop/check-real-server.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../../../../scripts/upstream-env.sh"

work=$(mktemp -d)
server=""
cleanup() {
  if [ -n "$server" ]; then
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT
mkdir -p "$work/home" "$work/base" "$work/cwd"
export HOME="$work/home" T3CODE_TELEMETRY_ENABLED=false
unset XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS

port=$(node -e 'const s = require("net").createServer().listen(0, "127.0.0.1", () => { console.log(s.address().port); s.close(); });')
cd "$work/cwd"
node "$TALIA_UPSTREAM/apps/server/src/bin.ts" \
  serve --port "$port" --host 127.0.0.1 --base-dir "$work/base" >"$work/server.log" 2>&1 &
server=$!

ready=""
for _ in $(seq 180); do
  status=$(curl -s -o /dev/null -w '%{http_code}' -m 2 "http://127.0.0.1:$port/.well-known/t3/environment" || true)
  if [ "$status" = 200 ]; then
    ready=1
    break
  fi
  kill -0 "$server" 2>/dev/null || break
  sleep 1
done
if [ -z "$ready" ]; then
  echo "upstream's server did not come up; its log ends:" >&2
  tail -40 "$work/server.log" >&2
  exit 1
fi

node "$TALIA_UPSTREAM/apps/server/src/bin.ts" \
  auth session issue --base-dir "$work/base" --json >"$work/session.json"

cd "$here"
node --import ./register.mjs check-real-server.mjs "$port" "$work/session.json"
