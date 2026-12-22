#!/usr/bin/env bash
# Builds upstream's web app (apps/web) from the pinned commit, unmodified, into
# a directory talia can serve with `--static-dir`.
#
#   scripts/build-upstream-web.sh [out-dir]
#
# The default out-dir is ~/.cache/talia/web/<short commit>. If it already holds
# a build of the pinned commit the script prints the directory and does nothing.
#
# The build writes into the tree it runs in, and the pinned checkout is shared,
# so the build runs in a temporary git worktree of it under ~/code/t3code-wt,
# which is removed afterwards. Dependencies are linked from pnpm's store.
# Takes a few minutes and about 2 GB of memory.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/upstream-env.sh"

out="${1:-$HOME/.cache/talia/web/${UPSTREAM_COMMIT:0:7}}"
stamp="$out/.talia-upstream-commit"
if [ -f "$out/index.html" ] && [ "$(cat "$stamp" 2>/dev/null)" = "$UPSTREAM_COMMIT" ]; then
  echo "$out"
  exit 0
fi

work="${TALIA_WEB_BUILD_WORKTREE:-$HOME/code/t3code-wt/web-build-$$}"
cleanup() {
  git -C "$TALIA_UPSTREAM" worktree remove --force "$work" >/dev/null 2>&1 || true
}
trap cleanup EXIT

mkdir -p "$(dirname "$work")"
git -C "$TALIA_UPSTREAM" worktree add --detach "$work" "$UPSTREAM_COMMIT" >&2
(
  cd "$work"
  ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 \
    pnpm install --frozen-lockfile --offline >&2
  cd apps/web
  # No source maps: they double the size of the output and nothing reads them.
  T3CODE_WEB_SOURCEMAP=false pnpm run build >&2
)

rm -rf "$out"
mkdir -p "$(dirname "$out")"
cp -R "$work/apps/web/dist" "$out"
printf '%s\n' "$UPSTREAM_COMMIT" >"$stamp"
echo "$out"
