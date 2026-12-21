# What a worktree case leaves behind, run in the case's repository by both sides.
export GIT_OPTIONAL_LOCKS=0
echo "== worktrees"; git worktree list --porcelain
# Newer git makes refs/remotes/<name>/HEAD on fetch, older git only on clone.
echo "== refs"; git for-each-ref --format='%(refname) %(objectname) %(upstream)' |
  grep -v '^refs/remotes/[^ ]*/HEAD '
echo "== config"; git config --local --get-regexp '^(branch|extensions|submodule)\.'
git worktree list --porcelain | sed -n 's/^worktree //p' | tail -n +2 | while read -r wt; do
  echo "== worktree $wt"
  [ -d "$wt" ] || { echo missing; continue; }
  git -C "$wt" symbolic-ref -q HEAD
  git -C "$wt" rev-parse -q --verify HEAD
  git -C "$wt" status --porcelain=v2 --untracked-files=all --ignored
  git -C "$wt" ls-files -t -v --stage
  (cd "$wt" && find . -name .git -prune -o \( -type f -o -type l \) -print0 |
    LC_ALL=C sort -z | xargs -0 -r sha256sum | cut -c1-16,65-)
done
echo "== folders"
[ -d ../t3/worktrees ] && find ../t3/worktrees -mindepth 1 -maxdepth 2 | LC_ALL=C sort
true
