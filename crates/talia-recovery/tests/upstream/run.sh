#!/usr/bin/env bash
# Writes tests/expected/*.json with upstream's own recovery; see generate.mjs.
#
#   crates/talia-recovery/tests/upstream/run.sh [<case name>]...
#
# The script goes to Node on stdin with upstream's server package as the
# working directory, so imports resolve there and nothing is written into the
# checkout.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
mkdir -p "$here/../expected"
out="$(realpath "$here/../expected")"

# Upstream's temporary folders and HOME are ours to delete.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/home"
cd "$TALIA_UPSTREAM/apps/server"
env -u XDG_RUNTIME_DIR TMPDIR="$tmp" HOME="$tmp/home" \
  node --no-warnings --input-type=module - "$here/cases.mjs" "$out" "$tmp" "$@" < "$here/generate.mjs"
