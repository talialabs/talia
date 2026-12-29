#!/usr/bin/env bash
# The checks a builder runs before reporting: fmt, clippy and the tests of the
# crates its branch changed, not the whole workspace. The coordinator runs the
# whole workspace once per merge batch.
#
#   scripts/check-changed.sh [--base <rev>] [--dependents] [--only lint|tests] [--list] [-- <nextest args>]
#
# --base        what the branch is compared with. Default: the merge base with
#               $TALIA_BASE, or with origin/main.
# --dependents  also test the workspace crates that depend on a changed crate.
#               Use it when you changed a type or function other crates call.
# --only        one half: format and clippy, or the tests. For two machines side by side.
# --list        print the crates that would be checked, and stop.
#
# Changed means committed on the branch, staged, unstaged or untracked. A change
# to the root Cargo.toml, rust-toolchain.toml, clippy.toml, deny.toml or
# .config/ checks the whole workspace. Cargo.lock alone does not: a crate that
# gained a dependency changed its own Cargo.toml and is checked for that. A
# change only to docs/ checks nothing. A change to any crate's source also runs
# the tests that only read source (talia-source-rules), before the others.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

base=""
dependents=0
only=
list=0
while [ $# -gt 0 ]; do
  case "$1" in
    --base) base="$2"; shift 2 ;;
    --dependents) dependents=1; shift ;;
    --only) only="$2"; shift 2; [[ $only = lint || $only = tests ]] || { echo "--only lint or --only tests" >&2; exit 2; } ;;
    --list) list=1; shift ;;
    --) shift; break ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ -z "$base" ]; then
  for candidate in "${TALIA_BASE:-}" origin/main; do
    [ -n "$candidate" ] || continue
    if base=$(git merge-base HEAD "$candidate" 2>/dev/null); then break; fi
    base=""
  done
fi
[ -n "$base" ] || { echo "no base found; pass --base <rev>" >&2; exit 2; }

changed=$( { git diff --no-renames --name-only "$base"; git ls-files --others --exclude-standard; } | sort -u)

# Map changed paths to workspace packages. Prints "WORKSPACE" when a change
# reaches every crate.
packages=$(CHANGED="$changed" DEPENDENTS=$dependents python3 -I -c '
import json, os, subprocess, sys
changed = [p for p in os.environ["CHANGED"].split("\n") if p]
whole = ("Cargo.toml", "rust-toolchain.toml", "clippy.toml", "deny.toml")
if any(p in whole or p.startswith(".config/") for p in changed):
    print("WORKSPACE"); sys.exit()
# --no-deps: no resolution, so a dependency that is not downloaded yet does
# not stop the check. Edges between workspace crates come from path
# dependencies (normal, dev and build).
meta = json.loads(subprocess.run(
    ["cargo", "metadata", "--format-version", "1", "--no-deps"],
    check=True, stdout=subprocess.PIPE, text=True).stdout)
root = meta["workspace_root"] + "/"
members = set(meta["workspace_members"])
packages = [p for p in meta["packages"] if p["id"] in members]
dirs = {os.path.dirname(p["manifest_path"])[len(root):] + "/": p for p in packages}
picked = set()
for path in changed:
    for d, p in dirs.items():
        if path.startswith(d):
            picked.add(p["id"])
    # The server draws pages with these.
    if path.startswith(("native/Cargo.toml", "native/crates/page/src/", "native/crates/page/Cargo.toml", "native/vendor/blitz-", "native/vendor/parley_web/")):
        picked.update(p["id"] for p in packages if p["name"] == "talia-pages")
    # The file search is built with it.
    if path.startswith("native/vendor/fff-notify-debouncer-full/"):
        picked.update(p["id"] for p in packages if p["name"] == "talia-files")
if os.environ["DEPENDENTS"] == "1" and picked:
    by_dir = {os.path.dirname(p["manifest_path"]): p["id"] for p in packages}
    users = {}
    for p in packages:
        for dep in p["dependencies"]:
            target = by_dir.get(os.path.normpath(dep.get("path") or ""))
            if target:
                users.setdefault(target, set()).add(p["id"])
    todo = list(picked)
    while todo:
        for user in users.get(todo.pop(), ()):
            if user not in picked:
                picked.add(user); todo.append(user)
names = {p["id"]: p["name"] for p in meta["packages"]}
print(" ".join(sorted(names[i] for i in picked)))
')

if [ "$packages" = "WORKSPACE" ]; then
  scope=(--workspace)
  echo "checking the whole workspace: a workspace-level file changed"
elif [ -z "$packages" ]; then
  echo "no crate changed since $(git rev-parse --short "$base"); nothing to check"
  exit 0
else
  scope=()
  for p in $packages; do scope+=(-p "$p"); done
  [ $list -eq 1 ] || echo "checking: $packages"
fi
# These crates compare whole answers with upstream's, so what another crate puts into them shows only in their tests.
if [ "$packages" != "WORKSPACE" ] && [ "$only" != lint ]; then
  while read -r crate readers; do
    grep -q "^crates/$crate/src/" <<<"$changed" || continue
    for reader in $readers; do [[ " $packages " == *" $reader "* ]] || { scope+=(-p "$reader"); packages="$packages $reader"; }; done
  done <<'READERS'
talia-git talia-vcs talia-checkpoints
talia-pull-requests talia-mcp
talia-issues talia-mcp
talia-git-actions talia-mcp
talia-fold talia-timeline talia-reads
talia-timeline talia-thread-stream talia-reads talia-peers
talia-run talia-thread-stream
READERS
fi
[ $list -eq 0 ] || { [ "$packages" = "WORKSPACE" ] || echo "checking: $packages"; exit 0; }

set -x
if [ "$only" != tests ]; then
  if [ "$packages" = "WORKSPACE" ]; then cargo fmt --all --check; else cargo fmt "${scope[@]}" --check; fi
  "$root/scripts/heavy" cargo clippy "${scope[@]}" --all-targets -- -D warnings
fi
[ "$only" != lint ] || exit 0
if grep -qE '^crates/[^/]+/src/.*\.rs$' <<<"$changed"; then
  "$root/scripts/heavy" cargo test -q -p talia-source-rules --test it
fi
"$root/scripts/heavy" cargo nextest run "${scope[@]}" --no-tests=pass "$@"
