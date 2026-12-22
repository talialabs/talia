#!/usr/bin/env bash
# Records expected/gitgrep.json: what upstream answers while its content index
# is still being built. A copy of the upstream checkout is patched to never see
# the index as ready, and removed again.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
copy="$HOME/code/t3code-wt/talia-files-never-ready"
git -C "$TALIA_UPSTREAM" worktree add --quiet --detach "$copy"
trap 'git -C "$TALIA_UPSTREAM" worktree remove --force "$copy"' EXIT
(
  cd "$copy"
  ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 \
    "$here/../../../../scripts/heavy" pnpm install --frozen-lockfile --offline >/dev/null
)
ready='if (!contentIndexPending) return true;'
index="$copy/apps/server/src/workspace/WorkspaceSearchIndex.ts"
test "$(grep -cF "$ready" "$index")" = 1
sed -i "s/$ready/return false;/" "$index"
TALIA_UPSTREAM="$copy" TALIA_NEVER_READY=1 "$here/record.sh" gitgrep
