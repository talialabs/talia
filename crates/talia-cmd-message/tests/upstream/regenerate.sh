#!/usr/bin/env bash
# Decides the cases again with the pinned upstream and rewrites expected/.
#   regenerate.sh [--only <name>]...
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ $# -gt 0 ] || rm -rf "$here/expected"
exec "$here/../../../../tools/upstream-decide/run.sh" "$here/cases.mjs" "$here/expected" "$@"
