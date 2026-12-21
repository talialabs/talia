#!/usr/bin/env bash
# Runs cases.mjs through upstream's orchestrator and keeps what the tests read.
set -euo pipefail
tests="$(cd "$(dirname "$0")" && pwd)"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$tests/../../../tools/upstream-decide/run.sh" "$tests/cases.mjs" "$out"
python3 -I "$tests/trim.py" "$out" "$tests/expected"
