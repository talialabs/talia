#!/usr/bin/env bash
# Regenerates tests/data/ by running upstream's own functions under Node.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
. "$here/../../../scripts/upstream-env.sh"
TZ=UTC node "$here/upstream/generate.mjs" "$here/data"
node "$here/upstream/make-handoff-cap.mjs"
