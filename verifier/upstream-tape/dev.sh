#!/usr/bin/env bash
# dev.sh record|play|plain <tapes> <work> [test files...]
set -u
. "$(dirname "$0")/../../scripts/upstream-env.sh"
W=${TALIA_WT:-$HOME/code/t3code-wt/verifier-dev}; mode=$1; tapes=$2; work=$3; shift 3
rm -rf "$work"; mkdir -p "$work/dump" "$work/report" "$tapes"
files="${*:-replays/AcpRegistry replays/Claude.replay replays/Codex replays/Cursor replays/Fx replays/Kiro replays/Muse replays/OpenCode replays/Pi}"
only=(); [ -n "${ONLY:-}" ] && only=(-t "$ONLY")
cd $W/apps/server; unset XDG_RUNTIME_DIR
export TALIA_TAPE_DIR="$tapes" TALIA_TAPE_REPORT_DIR="$work/report" TALIA_DUMP_DIR="$work/dump" TALIA_UPSTREAM_COMMIT=$(git rev-parse HEAD) CI=1 
[ "$mode" = plain ] || export TALIA_TAPE_MODE=$mode
s=$(date +%s)
"$HOME/.t3/worktrees/talia/t3-fda61302-adfc6239bb956c41/scripts/heavy" ./node_modules/.bin/vp test run $files "${only[@]}" > "$work/vitest.log" 2>&1
echo "exit $? $(($(date +%s)-s))s"; grep -E "Test Files|Tests |FAIL|Error:" "$work/vitest.log" | sort | uniq -c | head -${LINES_MAX:-20}
