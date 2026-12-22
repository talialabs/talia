#!/usr/bin/env bash
# Writes expected/ from upstream's own code. With arguments, only those cases:
# `regenerate.sh --only <name>`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ $# -eq 0 ]; then rm -rf "$here/expected"; fi
"$here/../../../../tools/upstream-decide/run.sh" "$here/cases.mjs" "$here/expected" "$@"
