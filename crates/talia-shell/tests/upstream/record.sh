#!/usr/bin/env bash
# Records into expected/ which messages an archived thread counts, from the
# redesign's sources at $TALIA_REDESIGN (docs/upstream/redesign-delta.md).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node --no-warnings "$here/message-counts.mjs"
