#!/usr/bin/env bash
# Records upstream's answers into expected/. Run from anywhere. No editor of
# this machine is started; one installed in /usr/bin, /usr/local/bin or
# /snap/bin would show in the recording.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
env -i PATH="$PATH" HOME=/nonexistent TZ=UTC TMPDIR="${TMPDIR:-/tmp}" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$(command -v node)" "$here/editors.mjs"
