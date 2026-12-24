#!/usr/bin/env bash
set -u
cd "$(dirname "$0")/../.." || exit 2
. scripts/upstream-env.sh
out=$RUNNER_TEMP/orders
for i in $(seq 1 100); do
  parity/run 05-projects --talia target/debug/talia --no-write --verbose --dump "$out/$i" 2>&1 | grep -E "FAIL|MISSING|differs|shell:"
  node scripts/shell-order-probe/orders.mjs "$out/$i" "$i"
done
