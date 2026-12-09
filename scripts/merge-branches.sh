#!/usr/bin/env bash
# Merge builder branches into the current branch, one after another, for the
# coordinator. A conflict in Cargo.lock alone is resolved by keeping this
# branch's lock file and letting cargo add what the merged manifests need
# (`cargo metadata` without --locked only adds or drops entries; it does not
# move pinned versions). A branch with any other conflict is skipped and left
# for a person or its builder; the merge is aborted so the next branch can go.
#
#   scripts/merge-branches.sh [--check [--fresh-oracles]] <branch>...
#
# --check runs the workspace checks once after the whole batch, not once per
# branch. If they fail, the merged branches are listed in order so the batch
# can be bisected with `git bisect` on the first-parent chain.
# --fresh-oracles runs the Node oracles without their cache
# (TALIA_ORACLE_CACHE=off). Use it on every few batches and before a
# milestone, so a cache key that misses an input cannot hide a difference.
set -uo pipefail

check=0
if [ "${1:-}" = "--check" ]; then check=1; shift; fi
if [ $check -eq 1 ] && [ "${1:-}" = "--fresh-oracles" ]; then
  export TALIA_ORACLE_CACHE=off
  shift
fi
if [ $# -eq 0 ]; then
  echo "usage: $0 [--check [--fresh-oracles]] <branch>..." >&2
  exit 2
fi
if ! git diff --quiet || ! git diff --cached --quiet; then
  echo "the working tree has uncommitted changes; commit or set them aside first" >&2
  exit 2
fi

merged=()
skipped=()
for b in "$@"; do
  if git merge --no-ff --no-edit "$b" >/dev/null 2>&1; then
    merged+=("$b")
    echo "merged   $b"
    continue
  fi
  conflicts=$(git diff --name-only --diff-filter=U)
  if [ "$conflicts" = "Cargo.lock" ] \
    && git checkout --ours -- Cargo.lock \
    && { cargo metadata --format-version 1 --offline >/dev/null 2>&1 \
         || cargo metadata --format-version 1 >/dev/null; } \
    && git add Cargo.lock \
    && git commit --no-edit >/dev/null 2>&1; then
    merged+=("$b")
    echo "merged   $b (Cargo.lock regenerated)"
    continue
  fi
  if git rev-parse -q --verify MERGE_HEAD >/dev/null; then
    git merge --abort || { echo "could not abort the merge of $b; stopping" >&2; exit 1; }
  fi
  skipped+=("$b")
  if [ -n "$conflicts" ]; then
    echo "skipped  $b, conflicts in: $(echo "$conflicts" | tr '\n' ' ')"
  else
    echo "skipped  $b, the merge failed without a conflict (run git merge $b to see why)"
  fi
done

echo
echo "merged ${#merged[@]}, skipped ${#skipped[@]}"
[ ${#skipped[@]} -eq 0 ] || printf '  skipped: %s\n' "${skipped[@]}"

if [ $check -eq 1 ] && [ ${#merged[@]} -gt 0 ]; then
  echo
  echo "checking the batch once"
  if cargo fmt --all --check \
    && offload cargo clippy --workspace --all-targets -- -D warnings \
    && offload cargo nextest run --workspace --no-fail-fast; then
    echo "batch passes"
  else
    echo "batch fails; merged in this order (bisect on the first-parent chain):"
    printf '  %s\n' "${merged[@]}"
    exit 1
  fi
fi
[ ${#skipped[@]} -eq 0 ]
