#!/usr/bin/env bash
# Builds the release binary and upstream's web app into one folder that runs by
# itself, away from any target/:
#
#   scripts/package.sh [--web <directory>] [--program <file>] [folder]
#
# The folder is target/package by default; `scripts/install <folder>` installs
# it. `--web` takes another web app that is built already, such as the
# redesigned one. `--program` takes a talia that was built already of the same
# sources, and builds none (native/scripts/cut/kept-program).
#
# Only a commit is packed: with uncommitted changes it refuses, and it warns
# when the commit is not on origin/main.
#
#   <folder>/talia       start it with `<folder>/talia serve`
#   <folder>/web/        the web app; talia finds it beside itself
#   <folder>/VERSION     what both were built from
#
# An older package in the folder is replaced; stop a server that runs from it
# first. An installed one is refused. Data is elsewhere (~/.talia) and not
# touched. Nothing is started and no service is installed. See docs/running.md.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/.." && pwd)
# macOS has no `realpath -m`.
resolved() { python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$1"; }
usage() { echo "usage: scripts/package.sh [--web <directory>] [--program <file>] [folder]" >&2; exit 2; }
web=
program=
out=
while [ $# -gt 0 ]; do
  case "$1" in
    --web) [ $# -ge 2 ] || usage; web=$2; shift ;;
    --web=*) web=${1#--web=} ;;
    --program) [ $# -ge 2 ] || usage; program=$2; shift ;;
    --program=*) program=${1#--program=} ;;
    -*) usage ;;
    *) [ -z "$out" ] || usage; out=$1 ;;
  esac
  shift
done
out=$(resolved "${out:-${CARGO_TARGET_DIR:-$root/target}/package}")
# What is installed never changes: a server may run from it.
installed=$(resolved "$HOME/.local/share/talia-app")
versions=$(resolved "$HOME/.local/share/talia-apps")
if [ "$out" = "$installed" ] || [[ "$out/" == "$versions"/* ]]; then
  echo "$out is installed: pack into another folder, then scripts/install it" >&2
  exit 1
fi
if [ -n "$web" ] && [ ! -f "$web/index.html" ]; then
  echo "no built web app in $web" >&2
  exit 1
fi

if [ -n "$program" ] && [ ! -x "$program" ]; then
  echo "$program is not a program" >&2
  exit 1
fi

if [ -e "$out" ] && [ ! -f "$out/VERSION" ] && [ -n "$(ls -A "$out")" ]; then
  echo "$out exists and holds something else; name another folder" >&2
  exit 1
fi
uncommitted() { [ -n "$(git -C "$root" status --porcelain)" ]; }
if uncommitted; then
  echo "uncommitted changes in $root: commit them first, a package names the commit it is built from" >&2
  exit 1
fi
head=$(git -C "$root" rev-parse HEAD)
commit=$(git -C "$root" rev-parse --short HEAD)
warn_unmerged() {
  if ! git -C "$root" merge-base --is-ancestor "$head" origin/main 2>/dev/null; then
    echo "warning: $commit is not on origin/main" >&2
  fi
}
warn_unmerged
. "$here/upstream-env.sh"
if [ -n "$web" ]; then
  web=$(realpath "$web")
  from=$web
else
  web=$("$here/build-upstream-web.sh")
  from=${UPSTREAM_COMMIT:0:7}
fi
target=${CARGO_TARGET_DIR:-$root/target}
link=()
if [ -z "$program" ] && [ "$(uname)" = Linux ]; then
  mkdir -p "$target"
  # Cargo links again only for another name, not for another content.
  old="$(resolved "$target")/old-glibc-$(cksum <"$here/release/old-glibc.c" | cut -d' ' -f1).o"
  cc -O2 -c "$here/release/old-glibc.c" -o "$old"
  # -lm once more, behind the file that asks for it: some linkers read each library only once.
  link=(-- -C "link-arg=-Wl,--wrap=hypot,--wrap=hypotf" -C "link-arg=$old" -C link-arg=-lm)
fi
built=$program
if [ -z "$built" ]; then
  # TALIA_CARGO_SAYS: a file for the names of all that was built, for native/scripts/cut/warm.
  if [ -n "${TALIA_CARGO_SAYS:-}" ]; then exec 3>"$TALIA_CARGO_SAYS"; else exec 3>&2; fi
  (cd "$root" && "$here/heavy" cargo rustc --release -p talia-server --bin talia \
    ${TALIA_CARGO_SAYS:+--message-format=json-render-diagnostics} ${link[@]+"${link[@]}"}) >&3 3>&-
  exec 3>&-
  built=$target/release/talia
fi
# The build takes minutes: what was built must still be that commit.
if uncommitted || [ "$(git -C "$root" rev-parse HEAD)" != "$head" ]; then
  echo "$root changed while it was built; run this again" >&2
  exit 1
fi

mkdir -p "$out"
# A program that runs cannot be written to, but it can be replaced.
strip --strip-debug -o "$out/talia.new" "$built"
mv "$out/talia.new" "$out/talia"
rm -rf "${out:?}/web.new" "${out:?}/web.old"
cp -R "$web" "$out/web.new"
if [ -e "$out/web" ]; then mv "$out/web" "$out/web.old"; fi
mv "$out/web.new" "$out/web"
rm -rf "${out:?}/web.old"
printf 'talia %s\nweb app %s\n' "$commit" "$from" >"$out/VERSION"
warn_unmerged
echo "$out/talia"
