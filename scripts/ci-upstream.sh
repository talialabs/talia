#!/usr/bin/env bash
# What a GitHub runner needs of upstream, made once per pin and then kept in the Actions cache
# (.github/actions/upstream): Node, the checkout with the dependencies the comparisons run, and the
# built web app. The walk takes only Playwright of the web app's dependencies.
#
# It removes what setup-upstream.sh installed and does not run: never on a machine somebody works on.
set -euo pipefail
[ -n "${CI:-}" ] || { echo "ci-upstream.sh is for CI runners: it removes installed dependencies" >&2; exit 2; }
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

"$here/setup-upstream.sh"
. "$here/upstream-env.sh"
"$here/build-upstream-web.sh"

cd "$TALIA_UPSTREAM"
keep=$(mktemp -d)
playwright=$(realpath apps/web/node_modules/playwright)
cp -R "$playwright" "$keep/playwright"
cp -R "$(realpath "$playwright/../playwright-core")" "$keep/playwright-core"

find . -name node_modules -type d -prune -exec rm -rf {} +
CI=1 ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 pnpm install --frozen-lockfile --offline \
  --filter 't3...' --filter '!@t3tools/web' --filter '@t3tools/client-runtime...'
mkdir -p apps/web/node_modules
mv "$keep/playwright" "$keep/playwright-core" apps/web/node_modules/
rmdir "$keep"

# Only the program is run from here on.
rm -rf "${TALIA_NODE_DIR:?}/include" "${TALIA_NODE_DIR:?}/share" "${TALIA_NODE_DIR:?}/lib/node_modules"

du -sh "$TALIA_UPSTREAM" "$TALIA_NODE_DIR" "$HOME/.cache/talia/web"
