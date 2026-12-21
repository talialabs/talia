#!/usr/bin/env bash
# Runs one capture scenario with upstream's Node and SDK. See ../README.md.
#
#   verifier/claude-cli/tools/run.sh <scenario> [raw-output-dir]
#
# Raw captures hold account details. They go to a directory outside the
# repository (default: $TMPDIR/talia-claude-wire/raw) and are copied into
# ../captures only by scrub.py.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
scenario=${1:?usage: run.sh <scenario> [raw-output-dir]}
base=${CLAUDE_WIRE_BASE:-${TMPDIR:-/tmp}/talia-claude-wire}
export CLAUDE_WIRE_OUT=${2:-$base/raw}
export CLAUDE_WIRE_WORK=${CLAUDE_WIRE_WORK:-$base/work}
mkdir -p "$CLAUDE_WIRE_OUT" "$CLAUDE_WIRE_WORK"
. "$repo/scripts/upstream-env.sh"
# Run from the throwaway directory, never from the shared upstream checkout.
cd "$CLAUDE_WIRE_WORK"
exec node "$here/scenarios/$scenario.mjs"
