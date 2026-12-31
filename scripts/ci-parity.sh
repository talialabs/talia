#!/usr/bin/env bash
# All comparisons with upstream, as CI runs them. A scenario that fails is played once more: some orders
# are races, and one of them must not cost a whole run. Its name is printed as `FLAKY parity <name>`.
#   scripts/ci-parity.sh <talia> <folder for the records> [<i/n>: that part of the scenarios]
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit 2
# Two at a time, four servers: more would tell a busy runner from an idle one.
play() { parity/run "$@" --known --talia "$talia" --no-write --verbose --keep; }
talia=$1 records=$2
# What a comparison leaves out, and that it leaves out no more.
node --test parity/lib/run/*.test.mjs || exit 1
log=$(mktemp)
play --all --shard "${3:-1/1}" --jobs 2 --dump "$records" | tee "$log" && exit 0
failed=$(grep -oE '^[0-9]{2}-[a-z0-9-]+ +FAIL' "$log" | cut -d' ' -f1 | sort -u)
[ -n "$failed" ] || exit 1
echo "once more: $(echo $failed)"
# shellcheck disable=SC2086
play $failed --dump "$records/again" || exit 1
for name in $failed; do echo "FLAKY parity $name"; done
