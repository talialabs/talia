#!/usr/bin/env bash
# Records whole moves between two upstream servers into expected/:
#   scripts/heavy crates/talia-handoff/tests/upstream/record.sh
# or plays the same with talia on one side or both and compares:
#   scripts/heavy crates/talia-handoff/tests/upstream/record.sh --against talia upstream
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
export TALIA_UPSTREAM
unset XDG_RUNTIME_DIR
status=0
for scenario in ${SCENARIOS:-handoff}; do
  if [ "${1:-}" = "--against" ]; then
    got=$(mktemp)
    node "$here/$scenario.mjs" "$2" "$3" "$got"
    diff -u "$here/expected/$scenario.json" "$got" || status=1
    rm -f "$got"
  else
    mkdir -p "$here/expected"
    node "$here/$scenario.mjs" upstream upstream "$here/expected/$scenario.json"
  fi
done
exit $status
