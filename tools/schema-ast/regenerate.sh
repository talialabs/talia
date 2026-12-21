#!/usr/bin/env bash
# Regenerates talia-schema's descriptions and recorded cases from upstream's own
# code. Takes about a minute.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
. "$here/../../scripts/upstream-env.sh"
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
unset XDG_RUNTIME_DIR
HOME="$home" node "$here/export.mjs"
HOME="$home" node "$here/cases.mjs"
