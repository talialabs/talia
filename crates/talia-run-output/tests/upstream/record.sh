#!/usr/bin/env bash
# Records what upstream's runOutput.ts answers, for `cargo test` to compare with.
#
# Usage: record.sh <upstream-checkout>
#
#   <upstream-checkout>  a private worktree of the pinned upstream commit with its
#                        dependencies installed (AGENTS.md says how to make one). A test file
#                        is added to it; no tracked file changes.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../../.." && pwd)"
. "$root/scripts/upstream-env.sh"

upstream="$(cd "$1" && pwd)"
if [ "$upstream" = "$TALIA_UPSTREAM" ]; then
  echo "$0: use a private worktree, not the shared checkout" >&2
  exit 2
fi

mkdir -p "$here/../fixtures"
out="$(cd "$here/../fixtures" && pwd)"
cp "$here/TaliaRunOutput.test.ts" "$upstream/apps/server/src/orchestration-v2/"
cd "$upstream/apps/server"
unset XDG_RUNTIME_DIR
home="$(mktemp -d)"
trap 'rm -rf "$home"; rm -f "$upstream/apps/server/src/orchestration-v2/TaliaRunOutput.test.ts"' EXIT
env HOME="$home" TALIA_DUMP_DIR="$out" CI=1 \
  node "$upstream/node_modules/vite-plus/bin/vp" test run src/orchestration-v2/TaliaRunOutput
