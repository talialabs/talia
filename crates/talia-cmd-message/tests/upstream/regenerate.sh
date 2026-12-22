#!/usr/bin/env bash
# Writes expected/ from upstream's own code. With a file, only its cases are
# written, and with `--only <name>` one of them: `regenerate.sh cases --only <name>`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ $# -gt 0 ]; then
  files=("$1")
  shift
else
  files=(cases forked guests limited queued switched)
  rm -rf "$here/expected"
fi
for file in "${files[@]}"; do
  "$here/../../../../tools/upstream-decide/run.sh" "$here/$file.mjs" "$here/expected" "$@"
done
