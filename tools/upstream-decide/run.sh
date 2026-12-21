#!/usr/bin/env bash
# Runs cases through upstream's own orchestrator; see README.md.
#
#   tools/upstream-decide/run.sh <cases.mjs|cases.json> <out-dir> [--only <name>]...
#
# The script goes to Node on stdin with upstream's server package as the
# working directory, so imports resolve there and nothing is written into the
# checkout.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/../../scripts/upstream-env.sh"
[ $# -ge 2 ] || { sed -n '2,8p' "${BASH_SOURCE[0]}" >&2; exit 2; }

cases="$(realpath "$1")"
mkdir -p "$2"
out="$(realpath "$2")"
shift 2

# Upstream's temporary folders (a git folder for the threads) and HOME are ours
# to delete, also when a case fails.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/home"
cd "$TALIA_UPSTREAM/apps/server"
env -u XDG_RUNTIME_DIR TMPDIR="$tmp" HOME="$tmp/home" \
  node --no-warnings --input-type=module - "$cases" "$out" "$@" < "$here/decide.mjs"
