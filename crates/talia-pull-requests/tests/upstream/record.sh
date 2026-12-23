#!/usr/bin/env bash
# Records upstream's answers into expected/. Run from anywhere:
#   crates/talia-pull-requests/tests/upstream/record.sh [recorder...]
# A recorder is a .mjs file beside this one, without the suffix, or `links`
# for the decisions of link-cases.mjs (tools/upstream-decide); all by default.
# No network and no login of anyone: every request is answered by the script.
# What the redesigned web app reads beyond the pin is recorded from the merged
# tree (docs/upstream/redesign-delta.md), with its dependencies installed, at
# $TALIA_REDESIGN.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
names=("$@")
[ ${#names[@]} -gt 0 ] || names=($(cd "$here" && ls *.mjs | sed 's/\.mjs$//' | grep -vxE 'lib|harness|sandbox|service|fixtures|gitlab_fake|link-cases') links)
for name in "${names[@]}"; do
  if [ "$name" = links ]; then
    out=$(mktemp -d)
    trap 'rm -rf "$out"' EXIT
    "$here/../../../../tools/upstream-decide/run.sh" "$here/link-cases.mjs" "$out"
    python3 -I "$here/../../../talia-cmd-thread/tests/trim.py" "$out" "$here/expected/links"
    continue
  fi
  tree=$TALIA_UPSTREAM
  case $name in
    activity | detail | queries | talk) tree=${TALIA_REDESIGN:-$HOME/code/t3code-base} ;;
  esac
  env -i PATH="$PATH" HOME=/nonexistent TZ=UTC TALIA_UPSTREAM="$tree" "$node" "$here/$name.mjs"
done
