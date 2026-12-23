#!/usr/bin/env bash
# Records again what upstream does, and the statements it reads threads with.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$here/../.."
. "$crate/../../scripts/upstream-env.sh"
node "$here/make-fixtures.mjs"
node "$here/idle.mjs"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$crate/../../tools/upstream-decide/run.sh" "$here/cases.mjs" "$out"
python3 -I "$here/trim.py" "$out" "$crate/tests/fixtures/auto-settle"
