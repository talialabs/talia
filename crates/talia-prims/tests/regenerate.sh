#!/usr/bin/env bash
# Regenerates tests/data/ from Node and upstream's own code. The local time
# zone it records Date.parse in is set by the script.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
. "$here/../../../scripts/upstream-env.sh"
TZ=America/New_York node "$here/generate.mjs" "$here/data"
