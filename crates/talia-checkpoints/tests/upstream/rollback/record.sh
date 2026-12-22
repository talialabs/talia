#!/usr/bin/env bash
# Writes expected/ from upstream's own code. With `--only <name>` one case of
# one file is rewritten; give the file first: `record.sh decide --only <name>`.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ $# -gt 0 ]; then
  files=("$1")
  shift
else
  files=(decide execute)
  rm -rf "$here/expected"
fi
for file in "${files[@]}"; do
  "$here/../../../../../tools/upstream-decide/run.sh" "$here/$file.mjs" "$here/expected/$file" "$@"
done
