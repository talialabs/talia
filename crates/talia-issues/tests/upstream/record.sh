#!/usr/bin/env bash
# Records upstream's answers into expected/. Run from anywhere:
#   crates/talia-issues/tests/upstream/record.sh [recorder...]
# A recorder is a .mjs file beside this one, without the suffix, or `links` for
# the decisions of link-cases.mjs (tools/upstream-decide); all by default.
# No network and no login of anyone: every request is answered by the script.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
names=("$@")
[ ${#names[@]} -gt 0 ] || names=(queries reads writes agent links trackers gitlab forgejo azure hosted)
for name in "${names[@]}"; do
  if [ "$name" = links ]; then
    out=$(mktemp -d)
    "$here/../../../../tools/upstream-decide/run.sh" "$here/link-cases.mjs" "$out"
    python3 -I "$here/../../../talia-cmd-thread/tests/trim.py" "$out" "$here/expected/links"
    rm -rf "$out"
    continue
  fi
  env -i PATH="$PATH" HOME=/nonexistent TZ=UTC TALIA_UPSTREAM="$TALIA_UPSTREAM" "$node" "$here/$name.mjs"
done
