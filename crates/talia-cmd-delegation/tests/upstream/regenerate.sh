#!/usr/bin/env bash
# Writes expected/ from upstream's own code. With a file, only its cases are
# written, and with `--only <name>` one of them: `regenerate.sh request --only <name>`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ $# -gt 0 ]; then
  files=("$1")
  shift
else
  files=(request complete wake stop followup tools settle recover continue questions remote)
  rm -rf "$here/expected"
fi
for file in "${files[@]}"; do
  "$here/../../../../tools/upstream-decide/run.sh" "$here/$file.mjs" "$here/expected" "$@"
done
