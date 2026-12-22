#!/usr/bin/env bash
# The whole walk as GitHub runs it, half on each of two runners: its steps in four parts, the walk
# in a window as narrow as a phone's and the walk of an imported home. The walks of a half go side by
# side, and each line names the walk it is from.
#
#   scripts/ci-walk.sh <talia binary> <directory for pictures and logs> <half: 1 or 2>
set -uo pipefail
usage() { echo "usage: scripts/ci-walk.sh <talia binary> <out directory> <1|2>" >&2; exit 2; }
[ $# = 3 ] || usage
half=$3
case $half in 1) parts="1 2" ;; 2) parts="3 4" ;; *) usage ;; esac
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
binary=$1
out=$2
mkdir -p "$out"
export TALIA_HEAVY=1 # the runner is ours: nothing to take turns with

walk() {
  local name=$1
  shift
  "$root/crates/talia-server/tests/web/walk" --binary "$binary" --out "$out/$name" "$@" 2>&1 | sed -u "s/^/[$name] /"
}
# Upstream's server makes the home, which takes a while. Its rows name its paths.
imported() {
  local home
  home=$(mktemp -d)/home
  if ! "$root/crates/talia-import/tests/home/make" "$home" --turns 60 --threads 40 >"$out/make-home.log" 2>&1; then
    tail -30 "$out/make-home.log" | sed -u "s/^/[make-home] /"
    echo "[imported] FAIL  making the home to import"
    return 1
  fi
  walk imported --imported "$home"
}

declare -A walks=()
for part in $parts; do
  walk "part-$part" --shard "$part/4" &
  walks[$!]="part $part"
done
if [ "$half" = 1 ]; then
  walk small --size 390x844 &
  walks[$!]="small window"
else
  imported &
  walks[$!]="imported"
fi

failed=
for pid in "${!walks[@]}"; do
  wait "$pid" || failed="$failed, ${walks[$pid]}"
done
if [ -n "$failed" ]; then
  echo "FAIL: walks${failed#,}"
  exit 1
fi
echo "PASS: every walk of this half"
