#!/usr/bin/env bash
# Records what upstream's `RemoteDelegation.ts` does over a scripted link:
#   record-tasks.sh <private-upstream-worktree>
# (AGENTS.md says how to make one; one untracked test file is added to it.)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
. "$root/scripts/upstream-env.sh"
upstream=$(cd "$1" && pwd)
if [ "$upstream" = "$TALIA_UPSTREAM" ]; then
  echo "$0: use a private worktree, not the shared checkout" >&2
  exit 2
fi
cp "$here/TaliaRemoteTasks.test.ts" "$upstream/apps/server/src/peer/"
unset XDG_RUNTIME_DIR
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
record() {
  node "$here/task-cases.mjs" "$1" >"$home/cases.json"
  (cd "$upstream/apps/server" && env HOME="$home" CI=1 \
    TALIA_TASK_CASES="$home/cases.json" TALIA_TASK_OUT="$2" \
    node "$upstream/node_modules/vite-plus/bin/vp" test run src/peer/TaliaRemoteTasks)
}
record delegate "$root/crates/talia-cmd-delegation/tests/upstream/delegate-there.json"
record follow "$here/expected/tasks.json"
