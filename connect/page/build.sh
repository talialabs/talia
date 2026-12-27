#!/usr/bin/env bash
# Builds upstream's hosted web app as Talia's page, into connect/page/dist.
#
#   scripts/heavy connect/page/build.sh
#
# All of these must be set (connect/page/README.md says what they are):
#   TALIA_CONNECT_PAGE_URL
#   TALIA_CONNECT_RELAY_URL
#   TALIA_CONNECT_CLERK_PUBLISHABLE_KEY
#   TALIA_CONNECT_CLERK_JWT_TEMPLATE
#   TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID
#   TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID
#
# The build runs in a git worktree of the pinned upstream of its own, under ~/code/t3code-wt, which
# is removed afterwards. Takes a few minutes, about 4 GB of disk and up to 8 GB of memory.
# connect/page/dist is there only after a run that went through to the end.
set -euo pipefail

page="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$page/../.." && pwd)"
die() {
  echo "build.sh: $*" >&2
  exit 1
}

# Nothing is left from before: what is in dist at the end is what this run built.
out="$page/dist"
next="$page/dist.new"
rm -rf "$out" "$next"

# All six end up in the page, where anybody reads them, so each is looked at.
for name in TALIA_CONNECT_PAGE_URL TALIA_CONNECT_RELAY_URL TALIA_CONNECT_CLERK_PUBLISHABLE_KEY \
  TALIA_CONNECT_CLERK_JWT_TEMPLATE TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID; do
  value="${!name:-}"
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  [ -n "$value" ] || die "$name is not set (see connect/page/README.md)"
  [[ $value != sk_* ]] || die "$name is a secret key, which must never be in a page"
  printf -v "$name" '%s' "$value"
done

# The app leaves out sign-in without a word when an address is not as it expects, so look here.
origin='^https://[A-Za-z0-9.-]+(:[0-9]+)?/?$'
[[ $TALIA_CONNECT_PAGE_URL =~ $origin ]] || die "TALIA_CONNECT_PAGE_URL must be https://<host> without a path"
[[ $TALIA_CONNECT_RELAY_URL =~ $origin ]] || die "TALIA_CONNECT_RELAY_URL must be https://<host> without a path"
# A publishable key is Clerk's address followed by "$", in base64, after "pk_test_" or "pk_live_".
bad="TALIA_CONNECT_CLERK_PUBLISHABLE_KEY is not a publishable key of Clerk (pk_test_... or pk_live_...)"
publishable='^pk_(test|live)_([A-Za-z0-9+/]+)=*$'
[[ $TALIA_CONNECT_CLERK_PUBLISHABLE_KEY =~ $publishable ]] || die "$bad"
mode="${BASH_REMATCH[1]}"
encoded="${BASH_REMATCH[2]}"
while ((${#encoded} % 4)); do encoded+='='; done
frontend="$(printf %s "$encoded" | base64 -d 2>/dev/null | tr -d '\0')" || die "$bad"
address='^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+(:[0-9]+)?\$$'
[[ $frontend =~ $address ]] || die "$bad"
if [ "$mode" = live ]; then
  # A live key works only on the domain it was made for: the address is "clerk.<domain>".
  domain="${frontend%\$}"
  domain="${domain#clerk.}"
  host="${TALIA_CONNECT_PAGE_URL#https://}"
  host="${host%/}"
  [[ $host == "$domain" || $host == *".$domain" ]] ||
    die "the publishable key is for $domain, and the page is not under it"
fi
plain='^[A-Za-z0-9_-]+$'
for name in TALIA_CONNECT_CLERK_JWT_TEMPLATE TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID; do
  [[ ${!name} =~ $plain ]] || die "$name may hold letters, digits, - and _ only"
done
# The service gives the app's sign-in more than the command line's (connect/service/README.md, step 3).
[ "$TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID" != "$TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID" ] ||
  die "TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID must be another application than the command line's"

. "$repo/scripts/upstream-env.sh"
# A check that no longer finds what it is for would pass every page.
node "$page/check.mjs" --self-test

work="$HOME/code/t3code-wt/connect-page-build-$$"
trap 'rm -rf "$next"; git -C "$TALIA_UPSTREAM" worktree remove --force "$work" >/dev/null 2>&1 || true' EXIT
mkdir -p "$(dirname "$work")"
git -C "$TALIA_UPSTREAM" worktree add --detach --quiet "$work" "$UPSTREAM_COMMIT"

# Ours, on top of the pinned commit. `git apply` stops at the first change that no longer fits.
for patch in "$page"/patches/*.patch; do
  git -C "$work" apply "$patch" || die "${patch##*/} no longer applies to upstream $UPSTREAM_COMMIT"
done
node "$page/brand/logo.mjs" "$repo" "$work"
for icon in favicon.ico favicon-16x16.png favicon-32x32.png apple-touch-icon.png icon-192x192.png icon-512x512.png; do
  [ -f "$work/apps/web/public/$icon" ] || die "upstream has no public/$icon any more"
  cp "$page/brand/$icon" "$work/apps/web/public/$icon"
done
# Ours alone (patches/09).
cp "$page/brand/icon-maskable-512x512.png" "$work/apps/web/public/icon-maskable-512x512.png"
cp "$page/brand/app-icon.png" "$work/apps/web/src/assets/talia-app-icon.png"
# These tie their phone apps to their address.
rm -r "$work/apps/web/public/.well-known"

(
  cd "$work"
  ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 \
    pnpm install --frozen-lockfile --prefer-offline \
    --filter '@t3tools/scripts...' --filter '@t3tools/web...'
  # Upstream's build does not check types: a patch that still fits while a name it uses is gone
  # would fail only in the browser.
  tsc="$TALIA_UPSTREAM/node_modules/.pnpm/node_modules/typescript/bin/tsc"
  for folder in $(sed -n 's,^+++ b/\([^/]*/[^/]*\)/.*,\1,p' "$page"/patches/*.patch | sort -u); do
    echo "build.sh: types of $folder"
    node --max-old-space-size=8192 "$tsc" --noEmit -p "$folder/tsconfig.json" ||
      die "$folder does not type check with the patches"
  done
  # Their tests of what we changed, with ours in them.
  tests="$(sed -nE 's|^\+\+\+ b/(.*\.test\.tsx?)$|\1|p' "$page"/patches/*.patch | sort -u)"
  for test in $tests; do
    echo "build.sh: $test"
    (cd "$(cut -d/ -f1,2 <<<"$test")" && pnpm exec vp test run "$(cut -d/ -f3- <<<"$test")") || die "$test fails"
  done
  node "$page/translations.mjs" "$work" "$TALIA_CONNECT_PAGE_URL"
  cd apps/web
  # Only what is set here goes into the page: nothing from the shell it was started in.
  for name in $(compgen -e); do
    case $name in VITE_* | T3CODE_* | VERCEL* | APP_VERSION | GITHUB_REPOSITORY | NODE_ENV) unset "$name" ;; esac
  done
  VITE_HOSTED_APP_URL="$TALIA_CONNECT_PAGE_URL" \
    VITE_HOSTED_APP_CHANNEL=latest \
    T3CODE_RELAY_URL="$TALIA_CONNECT_RELAY_URL" \
    T3CODE_CLERK_PUBLISHABLE_KEY="$TALIA_CONNECT_CLERK_PUBLISHABLE_KEY" \
    T3CODE_CLERK_JWT_TEMPLATE="$TALIA_CONNECT_CLERK_JWT_TEMPLATE" \
    T3CODE_CLERK_CLI_OAUTH_CLIENT_ID="$TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID" \
    VITE_CLERK_APP_OAUTH_CLIENT_ID="$TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID" \
    T3CODE_WEB_SOURCEMAP=false \
    pnpm run build
)

cp -R "$work/apps/web/dist" "$next"
# The list of built files, which nothing asks the server for.
rm -r "$next/.vite"
cp "$page/_headers" "$page/_redirects" "$next/"
{
  printf 'This page is built from a web app under the licence below, with changes.\n\n'
  cat "$work/LICENSE"
} >"$next/LICENSE-upstream.txt"

# Before the renaming, which writes the page's address into the files whether it arrived or not.
node "$page/check.mjs" --settings "$next"
node "$page/rename.mjs" "$next" "$TALIA_CONNECT_PAGE_URL"
node "$page/check.mjs" "$next"
mv "$next" "$out"
echo "build.sh: $out"
