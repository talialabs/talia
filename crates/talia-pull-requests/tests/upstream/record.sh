#!/usr/bin/env bash
# Records upstream's answers into expected/. Run from anywhere:
#   crates/talia-pull-requests/tests/upstream/record.sh [recorder...]
# A recorder is a .mjs file beside this one, without the suffix; all by default.
# No network and no login of anyone: every request is answered by the script.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
names=("$@")
[ ${#names[@]} -gt 0 ] || names=($(cd "$here" && ls *.mjs | sed 's/\.mjs$//' | grep -vxE 'lib|harness'))
for name in "${names[@]}"; do
  env -i PATH="$PATH" HOME=/nonexistent TZ=UTC TALIA_UPSTREAM="$TALIA_UPSTREAM" "$node" "$here/$name.mjs"
done
