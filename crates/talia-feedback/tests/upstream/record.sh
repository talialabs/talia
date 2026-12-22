#!/usr/bin/env bash
# Records what upstream does with the cards of feedback reports, for `cargo test`.
#
# Usage: record.sh <upstream-checkout>
#
#   <upstream-checkout>  a private worktree of the pinned upstream commit with its
#                        dependencies installed (AGENTS.md says how to make one). A test
#                        file is added to it; no tracked file changes.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
upstream="$(cd "$1" && pwd)"
if [ "$upstream" = "$TALIA_UPSTREAM" ]; then
  echo "$0: use a private worktree, not the shared checkout" >&2
  exit 2
fi

cp "$here/TaliaFeedback.test.ts" "$upstream/apps/server/src/feedback/"
cd "$upstream/apps/server"
unset XDG_RUNTIME_DIR
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
env HOME="$home" TALIA_OUT="$here/../answers.json" CI=1 \
  node "$upstream/node_modules/vite-plus/bin/vp" test run src/feedback/TaliaFeedback
