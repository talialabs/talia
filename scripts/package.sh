#!/usr/bin/env bash
# Builds the release binary and upstream's web app into one folder that runs by
# itself, away from any target/:
#
#   scripts/package.sh [folder]      default: ~/.local/share/talia
#
#   <folder>/talia       start it with `<folder>/talia serve`
#   <folder>/web/        the web app; talia finds it beside itself
#   <folder>/VERSION     the commits both were built from
#
# An older package in the folder is replaced; stop a server that runs from it
# first. Data is elsewhere (~/.talia) and not touched. Nothing is started and no
# service is installed. See docs/running.md.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/.." && pwd)
out=$(realpath -m "${1:-$HOME/.local/share/talia}")

if [ -e "$out" ] && [ ! -f "$out/VERSION" ] && [ -n "$(ls -A "$out")" ]; then
  echo "$out exists and holds something else; name another folder" >&2
  exit 1
fi
. "$here/upstream-env.sh"
web=$("$here/build-upstream-web.sh")
(cd "$root" && "$here/heavy" cargo build --release -p talia-server --bin talia)
built=${CARGO_TARGET_DIR:-$root/target}/release/talia

mkdir -p "$out"
# A program that runs cannot be written to, but it can be replaced.
strip --strip-debug -o "$out/talia.new" "$built"
mv "$out/talia.new" "$out/talia"
rm -rf "${out:?}/web.new" "${out:?}/web.old"
cp -R "$web" "$out/web.new"
if [ -e "$out/web" ]; then mv "$out/web" "$out/web.old"; fi
mv "$out/web.new" "$out/web"
rm -rf "${out:?}/web.old"
commit=$(git -C "$root" rev-parse --short HEAD)
if [ -n "$(git -C "$root" status --porcelain)" ]; then commit="$commit with uncommitted changes"; fi
printf 'talia %s\nweb app %s\n' "$commit" "${UPSTREAM_COMMIT:0:7}" >"$out/VERSION"
echo "$out/talia"
