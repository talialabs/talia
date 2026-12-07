#!/usr/bin/env bash
# Regenerates the raw replay dumps from upstream T3 Code at the pinned commit.
#
# Usage: run.sh <upstream-checkout> <output-dir>
#
#   <upstream-checkout>  a working tree of pingdotgg/t3code at the pinned commit,
#                        with dependencies installed (see README.md)
#   <output-dir>         where the raw dumps are written, one JSON file per
#                        recording: <driver>/<fixture>.json
#
# Node must be the version upstream's package.json asks for (26.13.1 at the pin).
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <upstream-checkout> <output-dir>" >&2
  exit 2
fi

here="$(cd "$(dirname "$0")" && pwd)"
upstream="$(cd "$1" && pwd)"
mkdir -p "$2"
out="$(cd "$2" && pwd)"
testkit="$upstream/apps/server/src/orchestration-v2/testkit"

commit="$(git -C "$upstream" rev-parse HEAD)"

# Apply the dump hook unless it is already there.
cp "$here/TaliaDump.ts" "$testkit/TaliaDump.ts"
if ! grep -q taliaDumpReplayFixture "$testkit/ProviderReplayFixtures.ts"; then
  git -C "$upstream" apply "$here/ProviderReplayFixtures.patch"
fi

cd "$upstream/apps/server"
TALIA_DUMP_DIR="$out" TALIA_UPSTREAM_COMMIT="$commit" CI=1 \
  corepack pnpm exec vp test run \
  src/orchestration-v2/testkit/*ReplayFixtures.integration.test.ts
