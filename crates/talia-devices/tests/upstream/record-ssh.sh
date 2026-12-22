#!/usr/bin/env bash
# Records what upstream does with `ssh`, for tests/it/ssh.rs.
#
# Usage: record-ssh.sh <upstream-checkout>
#
# <upstream-checkout> is a private worktree of the pinned upstream commit with
# its dependencies installed (AGENTS.md says how to make one). A test file is
# added to it and one function is exported for that test; both are undone.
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
  rm -rf "$tmp" "$device/TaliaSsh.test.ts"
  git -C "$upstream" checkout -q -- apps/server/src/device/DeviceService.ts
}
trap cleanup EXIT
cp "$here/ssh.test.ts" "$device/TaliaSsh.test.ts"
sed -i 's/^const sshProbeFailureMessage = /export const sshProbeFailureMessage = /' "$device/DeviceService.ts"
mkdir "$tmp/home"
cd "$upstream/apps/server"
env -u XDG_RUNTIME_DIR HOME="$tmp/home" TMPDIR="$tmp" TZ=UTC CI=1 TALIA_OUT="$tmp/ssh.json" \
  node "$upstream/node_modules/vite-plus/bin/vp" test run src/device/TaliaSsh.test.ts
cp "$tmp/ssh.json" "$here/../expected/ssh.json"
