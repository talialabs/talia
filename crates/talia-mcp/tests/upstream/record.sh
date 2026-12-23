#!/usr/bin/env bash
# Records what upstream's own MCP endpoint answers, for `cargo test` to compare with.
#
# Usage: record.sh <upstream-checkout> [output-dir]
#
#   <upstream-checkout>  a private worktree of the pinned upstream commit with its
#                        dependencies installed (AGENTS.md says how to make one). Test files
#                        are added to it; no tracked file changes.
#   [output-dir]         where the recordings go; the default is ../fixtures.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../../.." && pwd)"
. "$root/scripts/upstream-env.sh"

upstream="$(cd "$1" && pwd)"
out="${2:-$here/../fixtures}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"

if [ "$upstream" = "$TALIA_UPSTREAM" ]; then
  echo "$0: use a private worktree, not the shared checkout" >&2
  exit 2
fi

cp "$here"/*.ts "$upstream/apps/server/src/mcp/"
# The gateway's cases go after the part of upstream's test that sets its world up.
{
  sed '/^it\.live(/,$d' "$upstream/apps/server/src/mcp/McpGateway.test.ts"
  cat "$here/gateway-cases.tail.ts"
} > "$upstream/apps/server/src/mcp/TaliaMcpGateway.test.ts"
rm "$upstream/apps/server/src/mcp/gateway-cases.tail.ts"
cd "$upstream/apps/server"
unset XDG_RUNTIME_DIR
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
env HOME="$home" TALIA_DUMP_DIR="$out" TALIA_MCP_HERE="$here" CI=1 \
  TALIA_UPSTREAM_COMMIT="$(git -C "$upstream" rev-parse HEAD)" \
  node "$upstream/node_modules/vite-plus/bin/vp" test run ${TALIA_MCP_ONLY:-src/mcp/Talia}

# What the crate itself reads.
if [ $# -lt 2 ]; then
  mkdir -p "$here/../../data"
  for file in tools.json widget-tools.json events.json html_bootstrap.html entities.json LICENSE.upstream; do
    if [ -f "$out/$file" ]; then mv "$out/$file" "$here/../../data/$file"; fi
  done
  env HOME="$home" node "$here/themes.record.mjs" "$upstream" "$here/../../data" "$out"
  env HOME="$home" node "$here/thread_links.mjs" "$upstream" "$out"
  env HOME="$home" node "$here/pull_request_urls.mjs" "$upstream" "$out"
fi
