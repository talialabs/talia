#!/usr/bin/env bash
# Sets up the pinned upstream checkout on this machine: a private copy of the
# Node version upstream needs, pnpm, the checkout itself and its dependencies
# (about 5 GB). Safe to run again; finished steps are skipped.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
. "$here/upstream-pin.sh"

if [ ! -x "$TALIA_NODE_DIR/bin/node" ]; then
  name="$(basename "$TALIA_NODE_DIR")"
  parent="$(dirname "$TALIA_NODE_DIR")"
  mkdir -p "$parent"
  tmp="$(mktemp -d)"
  base="https://nodejs.org/dist/v${UPSTREAM_NODE_VERSION}"
  curl -sSfL "$base/$name.tar.xz" -o "$tmp/$name.tar.xz"
  curl -sSfL "$base/SHASUMS256.txt" -o "$tmp/SHASUMS256.txt"
  (cd "$tmp" && grep " $name.tar.xz\$" SHASUMS256.txt | { sha256sum -c - 2>/dev/null || shasum -a 256 -c -; })
  tar -xJf "$tmp/$name.tar.xz" -C "$parent"
  rm -rf "$tmp"
fi
export PATH="$TALIA_NODE_DIR/bin:$PATH"

if [ "$(pnpm --version 2>/dev/null || true)" != "$UPSTREAM_PNPM_VERSION" ]; then
  npm install -g "pnpm@$UPSTREAM_PNPM_VERSION"
fi

if [ ! -e "$TALIA_UPSTREAM/.git" ]; then
  git init -q "$TALIA_UPSTREAM"
  git -C "$TALIA_UPSTREAM" remote add origin "$UPSTREAM_REPO"
fi
if [ "$(git -C "$TALIA_UPSTREAM" rev-parse -q --verify HEAD 2>/dev/null || true)" != "$UPSTREAM_COMMIT" ]; then
  git -C "$TALIA_UPSTREAM" fetch -q --depth 1 origin "$UPSTREAM_COMMIT"
  git -C "$TALIA_UPSTREAM" checkout -q --detach FETCH_HEAD
fi

cd "$TALIA_UPSTREAM"
ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 pnpm install --frozen-lockfile

echo "upstream ready: $TALIA_UPSTREAM at $(git rev-parse --short HEAD), node $(node --version), pnpm $(pnpm --version)"
