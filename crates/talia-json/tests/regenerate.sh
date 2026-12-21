#!/usr/bin/env bash
# Regenerates tests/data/ from Node and upstream's own code.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
. "$here/../../../scripts/upstream-env.sh"
node "$here/generate.mjs" "$here/data"
