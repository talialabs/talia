#!/usr/bin/env bash
# Records upstream's answers into expected/routes.json. Nothing is connected.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
env -i PATH="$PATH" HOME=/nonexistent TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$(command -v node)" "$here/routes.mjs"
