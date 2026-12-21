# What a case leaves behind, run in the case's repository by both sides.
export GIT_OPTIONAL_LOCKS=0
echo "== head"; git symbolic-ref -q HEAD; git rev-parse -q --verify HEAD
echo "== refs"; git for-each-ref --format='%(refname) %(objectname)'
for ref in $(git for-each-ref --format='%(refname)' refs/t3 refs/t3code); do
  echo "== commit $ref"; git cat-file -p "$ref"; git ls-tree -r "$ref"
done
echo "== status"; git -c core.quotePath=true status --porcelain=v2 --untracked-files=all --ignored
echo "== index"; git -c core.quotePath=true ls-files -v --stage
echo "== files"
find . -name .git -prune -o \( -type f -o -type l \) -print0 | LC_ALL=C sort -z |
  xargs -0 -r sha256sum | cut -c1-16,65-
echo "== leftovers"
common=$(git rev-parse --git-common-dir)
# t3-checkpoint-indexes is upstream's kept-index cache, which talia-git lacks.
ls -A "$common" "$common/objects" | grep -E 't3-|tmp_objdir' | grep -vx t3-checkpoint-indexes || true
# Whether fsck mentions an unborn HEAD depends on the git version.
echo "== fsck"; git fsck --connectivity-only --no-dangling --no-progress 2>&1 |
  grep -v '^notice: HEAD points to an unborn branch ' || true
