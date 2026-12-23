#!/usr/bin/env bash
# Records upstream's answers into failure.json, oauth-callback.json, tool-results.json and pages.json.
# Run from anywhere. The script goes to Node on stdin, so that imports resolve in upstream's server
# package.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
cd "$TALIA_UPSTREAM/apps/server"
TZ=UTC node --input-type=module - < "$here/failure.mjs" > "$here/failure.json"
TZ=UTC node --input-type=module - < "$here/oauth-callback.mjs" > "$here/oauth-callback.json"
TZ=UTC node --input-type=module - < "$here/tool-results.mjs" > "$here/tool-results.json"
TZ=UTC node --input-type=module - < "$here/pages.mjs" > "$here/pages.json"
