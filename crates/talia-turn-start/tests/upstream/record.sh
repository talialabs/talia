#!/usr/bin/env bash
# Records again what upstream does with the scenarios. Give scenario names to
# record only those.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../../../scripts/upstream-env.sh"
# Upstream's modules must not find the state of an installed server.
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
env -u XDG_RUNTIME_DIR HOME="$home" T3CODE_HOME="$home/t3" node "$here/record.mjs" "$@"
