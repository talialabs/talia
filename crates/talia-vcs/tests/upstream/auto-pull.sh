#!/usr/bin/env bash
# Records what upstream's autoPullProjects does to the repositories of
# auto-pull.json into auto-pull.expected.json. Its HOME and git config are
# temporary; no network.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/home"
printf '[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n' >"$tmp/home/.gitconfig"
env -i PATH="$PATH" HOME="$tmp/home" GIT_CONFIG_GLOBAL="$tmp/home/.gitconfig" GIT_CONFIG_NOSYSTEM=1 \
  GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z LANG=C.UTF-8 TZ=UTC \
  TMPDIR="$tmp" TALIA_UPSTREAM="$TALIA_UPSTREAM" \
  "$node" --no-warnings "$here/auto-pull.mjs"
