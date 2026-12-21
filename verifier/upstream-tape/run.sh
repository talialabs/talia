#!/usr/bin/env bash
# Records tapes from upstream's replay harness, or plays them back in it in
# place of the real adapters and compares the final state with the answer key.
# See ../tapes/README.md.
#
# Usage: run.sh record|play <upstream-checkout> <tape-dir> <work-dir>
#
#   <upstream-checkout>  a private working tree of pingdotgg/t3code at the pinned
#                        commit, with dependencies installed (AGENTS.md). This
#                        script adds files to it and patches three test files.
#   <tape-dir>           record: where the tapes are written, <driver>/<name>.json
#                        play: where they are read from
#   <work-dir>           record: <work-dir>/dump gets the run's raw dumps
#                        play: <work-dir>/dump gets the dumps, <work-dir>/report one
#                        playback report per tape; then the dumps are compared
#                        with the answer key
#
# Environment:
#   TALIA_TAPE_SET=registry   upstream's own recordings (default; ../expected/)
#   TALIA_TAPE_SET=daily      the daily-use scenarios (../expected-daily/)
#   TALIA_TAPE_FILES=...      test files to run, relative to apps/server
#                             (registry only; default: every driver)
#   TALIA_TAPE_ONLY=<text>    only the tests whose name contains <text>
#   TALIA_TAPE_BATCH_GAP_MS   play: real milliseconds before a batch that updates an
#                             entity the previous batch updated (default 30; see README)
#   TALIA_TAPE_STALL_MS       play: fail a run that makes no progress for this long
#                             (default 30000)
set -euo pipefail

if [ "$#" -ne 4 ] || { [ "$1" != record ] && [ "$1" != play ]; }; then
  echo "usage: $0 record|play <upstream-checkout> <tape-dir> <work-dir>" >&2
  exit 2
fi

mode="$1"
here="$(cd "$(dirname "$0")" && pwd)"
verifier="$(cd "$here/.." && pwd)"
upstream="$(cd "$2" && pwd)"
mkdir -p "$3" "$4"
tapes="$(cd "$3" && pwd)"
work="$(cd "$4" && pwd)"
set_name="${TALIA_TAPE_SET:-registry}"
testkit="$upstream/apps/server/src/orchestration-v2/testkit"
contracts="$upstream/packages/contracts/src/orchestrationV2.ts"
commit="$(git -C "$upstream" rev-parse HEAD)"

# The hooks.
cp "$here/TaliaTape.ts" "$testkit/TaliaTape.ts"
cp "$verifier/upstream-dump/TaliaDump.ts" "$testkit/TaliaDump.ts"
if ! grep -q TaliaTape "$testkit/ProviderReplayHarness.ts"; then
  if grep -q taliaDumpReplayFixture "$testkit/ProviderReplayFixtures.ts"; then
    echo "$upstream has the dump hook without the tape hooks; use a fresh worktree" >&2
    exit 1
  fi
  git -C "$upstream" apply "$here/harness.patch"
fi

if [ "$set_name" = daily ]; then
  cp "$verifier"/upstream-dump/daily/*.ts "$testkit/"
  # As run-daily.sh does: the scenarios need upstream's server-only command schema.
  if ! grep -q '^export const OrchestrationV2InternalCommand = ' "$contracts"; then
    sed -i 's/^const OrchestrationV2InternalCommand = /export const OrchestrationV2InternalCommand = /' "$contracts"
  fi
  patch -s -d "$testkit" -p1 < "$here/daily.patch"
  files="src/orchestration-v2/testkit/TaliaDaily.integration.test.ts"
  key="$verifier/expected-daily"
  volatile="$verifier/volatile-daily.json"
else
  files="${TALIA_TAPE_FILES:-src/orchestration-v2/testkit/*ReplayFixtures.integration.test.ts}"
  key="$verifier/expected"
  volatile="$verifier/volatile.json"
fi

only=()
if [ -n "${TALIA_TAPE_ONLY:-}" ]; then only=(-t "$TALIA_TAPE_ONLY"); fi

rm -rf "$work/dump" "$work/report"
mkdir -p "$work/dump" "$work/report"
status=0
cd "$upstream/apps/server"
# shellcheck disable=SC2086 # $files is a glob or a list
TALIA_TAPE_MODE="$mode" TALIA_TAPE_DIR="$tapes" TALIA_TAPE_REPORT_DIR="$work/report" \
  TALIA_TAPE_BATCH_GAP_MS="${TALIA_TAPE_BATCH_GAP_MS:-30}" \
  TALIA_TAPE_STALL_MS="${TALIA_TAPE_STALL_MS:-30000}" \
  TALIA_DUMP_DIR="$work/dump" TALIA_UPSTREAM_COMMIT="$commit" CI=1 \
  pnpm exec vp test run $files "${only[@]}" > "$work/vitest.log" 2>&1 || status=$?
grep -E "Test Files|Tests " "$work/vitest.log" || true

if [ "$mode" = play ]; then
  python3 -I "$verifier/tools/tape_reports.py" "$work/report"
  python3 -I "$verifier/tools/compare_key.py" "$key" "$work/dump" "$volatile" || status=$?
fi
exit "$status"
