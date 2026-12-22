#!/usr/bin/env bash
# Records again what upstream's own code answers.
set -euo pipefail
cd "$(dirname "$0")/../.."
. ../../scripts/upstream-env.sh
node tests/oracle/stderr.mjs > tests/fixtures/stderr.json
