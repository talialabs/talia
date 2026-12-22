#!/usr/bin/env bash
# Records what upstream finds on the made-up machines of discovery/cases.json
# into expected/discovery.json. No network and no tailscale of this machine is
# asked.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
env -i PATH="$PATH" HOME=/nonexistent TZ=UTC TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$(command -v node)" "$here/discovery.mjs"
