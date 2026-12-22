#!/usr/bin/env bash
# Records what upstream asks of Expo and of a Simlock gateway, for
# tests/it/accounts.rs. Nothing is sent anywhere.
#
# Usage: record-accounts.sh <upstream-checkout>
#
# <upstream-checkout> is a private worktree of the pinned upstream commit with
# its dependencies installed (AGENTS.md says how to make one). A test file is
# added to it for the run and removed.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
upstream=$(cd "$1" && pwd)
if [ "$upstream" = "$TALIA_UPSTREAM" ]; then
  echo "$0: use a private worktree, not the shared checkout" >&2
  exit 2
fi
device="$upstream/apps/server/src/device"
tmp=$(mktemp -d)
cleanup() {
  rm -rf "$tmp" "$device/TaliaAccounts.test.ts"
}
trap cleanup EXIT
cp "$here/accounts.test.ts" "$device/TaliaAccounts.test.ts"
mkdir "$tmp/home"
cd "$upstream/apps/server"
env -u XDG_RUNTIME_DIR HOME="$tmp/home" TMPDIR="$tmp" TZ=UTC CI=1 TALIA_OUT="$tmp/accounts.json" \
  node "$upstream/node_modules/vite-plus/bin/vp" test run src/device/TaliaAccounts.test.ts
cp "$tmp/accounts.json" "$here/../expected/accounts.json"
