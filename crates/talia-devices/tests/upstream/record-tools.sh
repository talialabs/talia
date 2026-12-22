#!/usr/bin/env bash
# Records what upstream's device tools answer, for tests/it/agents.rs.
#
# Usage: record-tools.sh <upstream-checkout>
#
# <upstream-checkout> is a private worktree of the pinned upstream commit with
# its dependencies installed (AGENTS.md says how to make one). One test file is
# added to it; no tracked file changes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
upstream=$(cd "$1" && pwd)
if [ "$upstream" = "$TALIA_UPSTREAM" ]; then
  echo "$0: use a private worktree, not the shared checkout" >&2
  exit 2
fi
mcp="$upstream/apps/server/src/mcp"
{
  sed '/^const layerTest = /,$d' "$mcp/McpDeviceToolkit.test.ts"
  cat "$here/tools.tail.ts"
} >"$mcp/TaliaDeviceTools.test.ts"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp" "$mcp/TaliaDeviceTools.test.ts"' EXIT
mkdir "$tmp/home"
cd "$upstream/apps/server"
env -u XDG_RUNTIME_DIR HOME="$tmp/home" TMPDIR="$tmp" TZ=UTC CI=1 TALIA_OUT="$tmp/tools.json" \
  node "$upstream/node_modules/vite-plus/bin/vp" test run src/mcp/TaliaDeviceTools.test.ts
cp "$tmp/tools.json" "$here/../expected/tools.json"
