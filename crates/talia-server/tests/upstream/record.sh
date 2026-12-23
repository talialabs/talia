#!/usr/bin/env bash
# Records how upstream's whole server starts, answers on /ws and stops, into
# expected.json, and its page while it starts into page.expected.json. Needs scripts/setup-upstream.sh; writes nothing to the
# checkout.
#
# XDG_RUNTIME_DIR is unset: with it, upstream's server sets limits on systemd
# slices that every server of the same user shares.
#
#   scripts/heavy crates/talia-server/tests/upstream/record.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../../../../scripts/upstream-env.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/home" "$work/cwd"
export HOME="$work/home" T3CODE_TELEMETRY_ENABLED=false
unset XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS
node "$here/record.mjs" "$TALIA_UPSTREAM/apps/server/src/bin.ts" "$work" "$here/expected.json"
node "$here/page.mjs" "$TALIA_UPSTREAM/apps/server/src/httpResponseErrorGuard.ts" "$here/page.expected.json"
