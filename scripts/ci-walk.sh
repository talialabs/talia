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

# A step that failed is walked once more, alone with what it needs, on the same machine. If it passes then, the
# walk passes and the step is named as FLAKY: a race that somebody has to repair, not a reason to run everything again.
walk() {
  local name=$1 log=$out/$1.txt step
  shift
  "$root/crates/talia-server/tests/web/walk" --binary "$binary" --out "$out/$name" "$@" 2>&1 | tee "$log" | sed -u "s/^/[$name] /"
  [ "${PIPESTATUS[0]}" = 0 ] && return 0
  local steps=() again=()
  mapfile -t steps < <(sed -nE 's/^FAIL  (.*)  \(.*\)$/\1/p' "$log")
  # No step named: it broke before or after them. More than three: something is really wrong.
  [ ${#steps[@]} -ge 1 ] && [ ${#steps[@]} -le 3 ] || return 1
  while [ $# -gt 0 ]; do
    if [ "$1" = --shard ]; then shift 2; else again+=("$1"); shift; fi
  done
  for step in "${steps[@]}"; do
    "$root/crates/talia-server/tests/web/walk" --binary "$binary" --out "$out/$name-again" "${again[@]}" --only "$step" 2>&1 |
      sed -u "s/^/[$name, again] /"
    [ "${PIPESTATUS[0]}" = 0 ] || return 1
  done
  for step in "${steps[@]}"; do echo "FLAKY walk $step"; done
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
