#!/usr/bin/env bash
# Records tapes from upstream's replay tests, or lets upstream follow them.
# See ../README.md.
#
# Usage: run.sh record|play|plain <upstream-checkout> <tape-dir> <work-dir> [test files...]
#
#   record  run upstream one step at a time and write a tape and the final state per conversation
#   play    let upstream follow the tapes, without the real adapters
#   plain   let upstream schedule itself, and write only the final states
#
#   <upstream-checkout>  a private working tree at the pinned commit with dependencies installed
#                        (AGENTS.md); this script adds files to it and patches it
#   <tape-dir>           <driver>/<name>.json; may be ../tapes for play
#   <work-dir>           gets dump/ (final states), report/ and vitest.log
#
# Environment:
#   ONLY                 only the tests whose name contains this
#   TALIA_TAPE_POLICY    record: core-first (default), arrival or random:<seed>
#   TALIA_TAPE_STALL_MS  fail a run that makes no progress for this long (default 20000)
set -euo pipefail
if [ "$#" -lt 4 ]; then sed -n '2,20p' "$0" >&2; exit 2; fi

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
# shellcheck source=/dev/null
. "$repo/scripts/upstream-env.sh"
mode="$1"
upstream="$(cd "$2" && pwd)"
mkdir -p "$3" "$4"
tapes="$(cd "$3" && pwd)"
work="$(cd "$4" && pwd)"
shift 4
if [ "$upstream" = "$(cd "$TALIA_UPSTREAM" && pwd)" ]; then
  echo "run.sh changes the checkout: give it a private one, not the shared one" >&2
  exit 2
fi

cp "$here"/Talia*.ts "$upstream/apps/server/testkit/"
if ! grep -q TaliaTape "$upstream/apps/server/testkit/ProviderReplayFixtures.ts"; then
  git -C "$upstream" apply "$here/harness.patch"
fi

files=("$@")
if [ "${#files[@]}" -eq 0 ]; then
  files=(replays/{AcpRegistry,Claude,Codex,Cursor,Fx,Kiro,Muse,OpenCode,Pi}.replay.test.ts)
fi
only=()
if [ -n "${ONLY:-}" ]; then only=(-t "$ONLY"); fi

rm -rf "$work/dump" "$work/report"
mkdir -p "$work/dump" "$work/report"
TALIA_UPSTREAM_COMMIT="$(git -C "$upstream" rev-parse HEAD)"
export TALIA_UPSTREAM_COMMIT TALIA_TAPE_DIR="$tapes" TALIA_TAPE_REPORT_DIR="$work/report"
export TALIA_DUMP_DIR="$work/dump" CI=1
if [ "$mode" != plain ]; then export TALIA_TAPE_MODE="$mode"; fi
unset XDG_RUNTIME_DIR
cd "$upstream/apps/server"
status=0
"$repo/scripts/heavy" ./node_modules/.bin/vp test run "${files[@]}" "${only[@]}" \
  > "$work/vitest.log" 2>&1 || status=$?
grep -E "Test Files|Tests |^ FAIL" "$work/vitest.log" | sort -u || true
exit "$status"
