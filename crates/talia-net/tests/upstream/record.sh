#!/usr/bin/env bash
# Writes expected.json from upstream's own code (see record.mjs).
set -eo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh" >/dev/null
node "$here/record.mjs"
