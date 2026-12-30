#!/usr/bin/env bash
# Regenerates ../fixtures/window.json: upstream's output window for terminals,
# which is newer than the pin. Its one file is taken from GitHub, everything it
# imports from the pinned checkout. Takes seconds.
set -euo pipefail
commit=88c8676e4e7b20c21dfccba59061b8a325970499
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
curl -fsSL -o "$home/OutputProtocol.ts" \
  "https://raw.githubusercontent.com/pingdotgg/t3code/$commit/apps/server/src/terminal/OutputProtocol.ts"
cd "$here"
env -u XDG_RUNTIME_DIR HOME="$home" TALIA_UPSTREAM_NEWER="$home" WINDOW_COMMIT="$commit" \
  node --import ./register.mjs window.mjs
