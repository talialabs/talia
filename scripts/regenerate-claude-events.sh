#!/usr/bin/env bash
# Records again what upstream's Claude adapter emits for the scenarios in
# crates/talia-claude-events/tests/upstream (into tests/fixtures). Works in an
# upstream worktree of its own; KEEP=1 leaves it for the next run.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/upstream-env.sh"
crate=$root/crates/talia-claude-events
copy=${CLAUDE_EVENTS_UPSTREAM:-$HOME/code/t3code-wt/claude-events}
if [ ! -d "$copy" ]; then
  git -C "$TALIA_UPSTREAM" worktree add --detach "$copy"
fi
if [ ! -d "$copy/node_modules" ]; then
  (cd "$copy" && ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 \
    "$root/scripts/heavy" pnpm install --frozen-lockfile --offline)
fi
adapters=$copy/apps/server/src/orchestration-v2/Adapters
cp "$crate/tests/upstream/claudeEventsScenarios.ts" "$adapters/"
sed "s#@OUT@#$crate/tests/fixtures#" "$crate/tests/upstream/record.test.ts" >"$adapters/claudeEventsRecord.test.ts"
rm -rf "$crate/tests/fixtures"
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
(cd "$copy/apps/server" && env -u XDG_RUNTIME_DIR HOME="$home" \
  "$root/scripts/heavy" node_modules/.bin/vp test run src/orchestration-v2/Adapters/claudeEventsRecord.test.ts "$@")
if [ -z "${KEEP:-}" ]; then
  git -C "$TALIA_UPSTREAM" worktree remove --force "$copy"
fi
