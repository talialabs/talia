#!/usr/bin/env bash
set -u
cd "$(dirname "$0")/../.." || exit 2
. scripts/upstream-env.sh
out=$RUNNER_TEMP/orders
play() { parity/run 05-projects $serial --no-write --verbose --dump "$out/$1" 2>&1 | grep -E "FAIL|MISSING|differs|shell:" ; node scripts/shell-order-probe/orders.mjs "$out/$1" "$1"; }
serial=
echo "=== idle runner, both sides at once"
for i in $(seq 1 80); do play $i; done
serial=--serial
echo "=== idle runner, one side after the other"
for i in $(seq 101 150); do play $i; done
echo "=== with the probe in upstream"
python3 -I scripts/shell-order-probe/patch.py "$TALIA_UPSTREAM" || exit 1
for i in $(seq 201 230); do
  : > /tmp/shell-order-probe.log
  play $i
  sed "s/^/PROBE run=$i /" /tmp/shell-order-probe.log
done
