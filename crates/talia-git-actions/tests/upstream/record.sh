#!/usr/bin/env bash
# Records what upstream's server answers to the steps of cases/*.json into
# expected/. Each case gets its own server, state directory and HOME, all
# temporary. Run from anywhere:
#   crates/talia-git-actions/tests/upstream/record.sh [case-name-substring]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
exec env -i PATH="$PATH" HOME=/nonexistent TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" --import "$here/../../../../parity/lib/upstream.mjs" "$here/record.mjs" "$@"
