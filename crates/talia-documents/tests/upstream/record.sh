#!/usr/bin/env bash
# Records what upstream's document worker says of the files its own tests
# build, and of the samples of samples.py, into ../it/cases.
#   crates/talia-documents/tests/upstream/record.sh <a private copy of upstream with its dependencies>
# The copy is edited; never give it the shared checkout.
set -euo pipefail
copy=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
. "$root/scripts/upstream-env.sh"
[ "$copy" != "$(cd "$TALIA_UPSTREAM" && pwd)" ] || { echo "that is the shared checkout"; exit 2; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/record" "$work/samples" "$work/home"
git -C "$copy" checkout -q apps/server/src/provider/documentTextWorker.ts
(cd "$copy" && node "$here/record.patch.mjs")
(cd "$copy/apps/server" && HOME="$work/home" XDG_RUNTIME_DIR= TALIA_RECORD="$work/record" \
  "$root/scripts/heavy" pnpm exec vp test run src/provider/DocumentText.test.ts --maxWorkers=1)
python3 -I "$here/samples.py" "$work/samples"
(cd "$copy/apps/server" && HOME="$work/home" TALIA_RECORD="$work/record" \
  node "$here/run.mjs" "$work/samples")
python3 -I "$here/collect.py" "$work/record" "$here/../it/cases"
