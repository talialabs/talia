#!/usr/bin/env bash
# The whole walk as GitHub runs it: its parts, the walk in a window as narrow as a phone's and the
# walk of an imported home, all side by side on one runner. Each line names the walk it is from.
#
#   scripts/ci-walk.sh <talia binary> <directory for pictures and logs>
set -uo pipefail
[ $# = 2 ] || { echo "usage: scripts/ci-walk.sh <talia binary> <out directory>" >&2; exit 2; }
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
for part in 1 2 3; do
  walk "part-$part" --shard "$part/3" &
  walks[$!]="part $part"
done
walk small --size 390x844 &
walks[$!]="small window"
imported &
walks[$!]="imported"

failed=
for pid in "${!walks[@]}"; do
  wait "$pid" || failed="$failed, ${walks[$pid]}"
done
if [ -n "$failed" ]; then
  echo "FAIL: walks${failed#,}"
  exit 1
fi
echo "PASS: every walk"
