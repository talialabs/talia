#!/usr/bin/env bash
# Records what `src/forge.rs`, `src/references.rs` and the milestones of
# `src/tests/milestones.rs` are compared with.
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

node "$here/record-standing.mjs"
cp "$here/TaliaForge.test.ts" "$here/TaliaWorkflowMilestones.test.ts" \
  "$upstream/apps/server/src/workflows/"
cd "$upstream/apps/server"
unset XDG_RUNTIME_DIR
home="$(mktemp -d)"
trap 'rm -rf "$home"
  rm -f "$upstream/apps/server/src/workflows/TaliaForge.test.ts" \
    "$upstream/apps/server/src/workflows/TaliaWorkflowMilestones.test.ts"' EXIT
env HOME="$home" TALIA_DUMP="$here/../fixtures/forge-calls.json" \
  TALIA_SUBJECTS="$here/../fixtures/subjects.json" \
  TALIA_LINKED="$here/../fixtures/linked.json" CI=1 \
  node "$upstream/node_modules/vite-plus/bin/vp" test run src/workflows/TaliaForge
env HOME="$home" TALIA_DUMP_MILESTONES="$here/../fixtures/milestones.json" CI=1 \
  node "$upstream/node_modules/vite-plus/bin/vp" test run src/workflows/TaliaWorkflowMilestones
