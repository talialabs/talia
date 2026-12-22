#!/usr/bin/env python3
"""Writes cases.json: the scripted repositories and the operations run on them."""

import json
import pathlib

R = "refs/t3/orchestration-v2/checkpoints/scope/ordinal/"
ONE, TWO, THREE = R + "1", R + "2", R + "3"


def op(name, **input):
    return {"op": name, "input": input}


def sh(*lines):
    return {"sh": list(lines)}


SNAPSHOT = op("snapshot")


def capture(ref, previous=None, **more):
    if previous:
        more["previousCheckpointRef"] = previous
    return op("captureCheckpoint", checkpointRef=ref, **more)


def diffs(a=ONE, b=TWO):
    refs = {"fromCheckpointRef": a, "toCheckpointRef": b}
    return [
        op("patch", **refs),
        op("diffCheckpoints", ignoreWhitespace=True, **refs),
        op("diffCheckpoints", ignoreWhitespace=False, format="numstat", **refs),
        op("listAuthoredPaths", **refs),
        op("turnFiles", **refs),
    ]


def restore(ref, **more):
    return op("restoreCheckpoint", checkpointRef=ref, **more)


def turn(change, restore_first=True):
    """Capture, change, capture, diff, restore the first and then the second."""
    steps = [capture(ONE), sh(*change), capture(TWO, ONE), SNAPSHOT, *diffs()]
    if restore_first:
        steps += [restore(ONE), SNAPSHOT, restore(TWO), SNAPSHOT]
    return steps


BASE = [
    "printf 'one\\ntwo\\nthree\\n' > a.txt",
    "mkdir dir && printf 'b\\n' > dir/b.txt",
    "printf '*.log\\nignored/\\n' > .gitignore",
    "git add -A && git commit -qm base",
]
CHANGE = [
    "printf 'one\\nTWO\\nthree\\nfour\\n' > a.txt",
    "rm dir/b.txt",
    "printf 'new\\n' > new.txt",
    "printf 'noise\\n' > debug.log",
]

cases = []


def case(name, setup, steps, **more):
    cases.append({"name": name, "setup": setup, "steps": steps, **more})


case("clean", ["git init -q", *BASE], [
    op("detectRepository"),
    op("resolveCleanHead"),
    op("checkpointRef", scopeId="checkpoint-scope:thread:1", ordinalWithinScope=3),
    op("hasCheckpointRef", checkpointRef=ONE),
    op("diffCheckpoints", fromCheckpointRef=ONE, toCheckpointRef=TWO, ignoreWhitespace=False),
    restore(ONE),
    capture(ONE),
    op("hasCheckpointRef", checkpointRef=ONE),
    capture(TWO, ONE),
    op("captureHeadCheckpoint", checkpointRef=THREE, head="$HEAD"),
    op("copyCheckpointRef", fromCheckpointRef=ONE, toCheckpointRef=R + "9"),
    op("copyCheckpointRef", fromCheckpointRef=R + "8", toCheckpointRef=R + "7"),
    SNAPSHOT,
    *diffs(),
    op("deleteCheckpointRefs", checkpointRefs=[ONE, R + "9", ONE, R + "404"]),
    SNAPSHOT,
])
case("dirty", ["git init -q", *BASE, "printf 'staged\\n' > s.txt && git add s.txt",
               "printf 'unstaged\\n' >> a.txt", "printf 'u\\n' > untracked.txt"], [
    op("resolveCleanHead"),
    *turn(CHANGE),
])
case("untracked_and_ignored", ["git init -q", *BASE, "mkdir ignored && echo keep > ignored/x",
                               "echo log > a.log", "echo u > u.txt",
                               "echo forced > forced.log && git add -f forced.log",
                               "git rm -q --cached dir/b.txt"], [
    op("listWorkspaceFiles"),
    op("filterIgnoredPaths", paths=["a.txt", "a.log", "ignored/x", ":weird", "nothing"]),
    *turn(["echo changed > forced.log", "echo more > ignored/y", "rm u.txt"]),
])
case("no_commits", ["git init -q", "echo first > a.txt", "echo log > x.log",
                    "printf '*.log\\n' > .gitignore", "echo f > f.log && git add -f f.log"], [
    op("resolveCleanHead"),
    op("diffCheckpoints", fromCheckpointRef=ONE, toCheckpointRef=TWO,
       ignoreWhitespace=False, fallbackFromToHead=True),
    *turn(["echo second >> a.txt", "echo b > b.txt"]),
    restore(R + "404", fallbackToHead=True),
])
case("detached_head", ["git init -q", *BASE, "git checkout -q --detach"], [
    op("detectRepository"), op("resolveCleanHead"), *turn(CHANGE),
])
# A checkpoint made ready while a message is typed: the files changed after that
# are in it, also an edit of the same size and time. Then the index and HEAD change
# under a prepared one. The first capture comes after the first preparation, as
# upstream takes its own kept index rather than the prepared one from the second on.
case("prepared_draft", ["git init -q", *BASE, "printf 'u\\n' > untracked.txt",
                        "git config core.trustctime false",
                        "touch -d @1700000000 a.txt && git update-index --refresh -q",
                        "touch -d @1700000000 .git/index"], [
    op("prepareCheckpoint"),
    sh("printf 'one\\ntwo\\nTHREE\\n' > a.txt && touch -d @1700000000 a.txt",
       "rm dir/b.txt", "printf 'new\\n' > new.txt"),
    capture(ONE),
    SNAPSHOT,
    op("prepareCheckpoint"),
    sh("printf 'staged\\n' > s.txt && git add s.txt", "rm s.txt", "echo x >> a.txt"),
    capture(TWO, ONE),
    SNAPSHOT,
    *diffs(),
    op("prepareCheckpoint"),
    sh("git add -A && git commit -qm later", "echo y >> a.txt"),
    capture(THREE, TWO),
    SNAPSHOT,
    *diffs(TWO, THREE),
])
case("renames", ["git init -q", "seq 1 200 > long.txt", "seq 300 400 > other.txt",
                 "git add -A && git commit -qm base"],
     turn(["git mv long.txt moved.txt", "mkdir d && mv other.txt d/other.txt"]))
case("non_ascii_names", ["git init -q", "echo a > 'ünï code.txt'", "echo b > 'tab\there'",
                         "echo c > 'quote\"d'", "echo d > '日本.md'", "echo z > Z.txt",
                         "git add -A && git commit -qm base"], [
    op("listWorkspaceFiles"),
    *turn(["echo more >> 'ünï code.txt'", "echo more >> 'tab\there'", "echo more >> 'quote\"d'",
           "mv '日本.md' 'back\\slash.md'", "echo n > 'émoji 🎉.txt'", "echo y >> Z.txt",
           "echo k > a.txt"]),
])
case("large_and_binary", ["git init -q", "seq 1 300000 > big.txt", "printf 'a\\000b' > nul.bin",
                          "printf '%%PDF-1.7\\ntext\\n' > doc.pdf",
                          "printf '<svg/>\\n' > i.svg",
                          "git add -A && git commit -qm base"], [
    *turn(["sed -i '1000,1020s/7/seven/' big.txt", "printf 'c\\000d' > nul.bin",
           "printf 'more\\n' >> doc.pdf", "printf '<g/>\\n' >> i.svg",
           "printf 'x\\ny\\n' > new.png"], restore_first=False),
    op("diffCheckpoints", fromCheckpointRef=ONE, toCheckpointRef=TWO,
       ignoreWhitespace=False, maxOutputBytes=5000),
    op("diffCheckpoints", fromCheckpointRef=ONE, toCheckpointRef=TWO,
       ignoreWhitespace=False, format="numstat", maxOutputBytes=5),
    op("patch", fromCheckpointRef=ONE, toCheckpointRef=TWO, filePaths=["doc.pdf", "i.svg"]),
    op("patch", fromCheckpointRef=ONE, toCheckpointRef=TWO, filePaths=[]),
    restore(ONE),
    SNAPSHOT,
])
MERGE = ["git init -q", *BASE, "git checkout -qb side", "echo side > a.txt",
         "git commit -qam side", "git checkout -q main", "echo main > a.txt",
         "git commit -qam main", "git merge -q side >/dev/null || true"]
case("merge_in_progress", ["git init -q", *MERGE[1:]], [
    op("resolveCleanHead"),
    *turn(["echo resolved > a.txt", "git add a.txt && git commit -qm merged"]),
])
case("submodule", [
    "git init -q ../lib && (cd ../lib && echo l > l.txt && git add -A && git commit -qm lib)",
    "git init -q", "echo a > a.txt",
    "git submodule --quiet add ../lib lib >/dev/null 2>&1", "git add -A && git commit -qm base",
    "echo dirty > lib/dirty.txt",
], [
    capture(ONE),
    sh("echo changed > lib/l.txt", "echo a2 > a.txt"),
    capture(TWO, ONE),
    op("copyCheckpointRef", fromCheckpointRef=ONE, toCheckpointRef=THREE),
    SNAPSHOT,
    {"op": "snapshot", "cwd": "repo/lib"},
    *diffs(),
    restore(ONE),
    SNAPSHOT,
    {"op": "snapshot", "cwd": "repo/lib"},
    op("deleteCheckpointRefs", checkpointRefs=[ONE, TWO]),
    {"op": "snapshot", "cwd": "repo/lib"},
])
case("branch_switch", ["git init -q", *BASE, "git checkout -qb other", "echo other > other.txt",
                       "echo changed > a.txt", "git add -A && git commit -qm other",
                       "git checkout -q main"], [
    capture(ONE),
    sh("export GIT_COMMITTER_DATE='1700000100 +0000'", "git checkout -q other",
       "echo turn > turn.txt"),
    capture(TWO, ONE),
    SNAPSHOT,
    *diffs(),
    sh("export GIT_COMMITTER_DATE='1700000200 +0000'", "git add -A", "git commit -qm turn",
       "git checkout -q main"),
    capture(THREE, TWO),
    SNAPSHOT,
    *diffs(TWO, THREE),
    *diffs(ONE, THREE),
    restore(TWO),
    SNAPSHOT,
])
case("turn_start_ref", ["git init -q", *BASE], [
    capture(ONE),
    sh("echo between > between.txt"),
    capture(ONE + "-start"),
    sh("echo turn > turn.txt"),
    capture(TWO, ONE, turnStartRef=ONE + "-start"),
    SNAPSHOT,
])
case("pulled_commits", [
    "git init -q ../origin && cd ../origin", *BASE, "cd ../repo",
    "git clone -q ../origin .",
    "(cd ../origin && export GIT_COMMITTER_DATE='1700000050 +0000' && echo theirs > theirs.txt"
    " && git add -A && git commit -qm theirs)",
], [
    op("listRemotes"),
    capture(ONE),
    sh("export GIT_COMMITTER_DATE='1700000100 +0000'", "git pull -q", "echo mine > mine.txt",
       "git add -A", "git commit -qm mine", "echo loose > loose.txt"),
    capture(TWO, ONE),
    SNAPSHOT,
    *diffs(),
])
case("merged_during_turn", MERGE[:-1], [
    capture(ONE),
    sh("export GIT_COMMITTER_DATE='1700000100 +0000'", "git merge -q side >/dev/null || true",
       "echo both > a.txt", "git add a.txt", "git commit -qm merged"),
    capture(TWO, ONE),
    *diffs(),
])
case("subdirectory", ["git init -q", *BASE, "echo top > top.txt"], [
    op("detectRepository"),
    op("listWorkspaceFiles"),
    capture(ONE),
    sh("echo in > in.txt", "echo out >> ../a.txt"),
    capture(TWO, ONE),
    SNAPSHOT,
    *diffs(),
    restore(ONE),
    SNAPSHOT,
], cwd="repo/dir")
case("ignored_workspace", ["git init -q", *BASE, "mkdir ignored && echo x > ignored/x"], [
    capture(ONE),
], cwd="repo/ignored")
case("nested_and_unborn_repos", [
    "git init -q", *BASE,
    "git init -q nested && (cd nested && echo n > n && git add -A && git commit -qm n)",
    "git init -q unborn && echo u > unborn/u",
    "git init -q owned && (cd owned && echo o > o && git add -A && git commit -qm o)",
], turn(["echo changed > owned/o", "echo c >> a.txt"], restore_first=False) + [
    capture(THREE, excludePaths=["owned", "unborn"]),
    SNAPSHOT,
    op("diffCheckpoints", fromCheckpointRef=ONE, toCheckpointRef=TWO,
       ignoreWhitespace=False, excludePaths=["owned"]),
    restore(THREE, excludePaths=["owned", "unborn"]),
    SNAPSHOT,
])
case("flagged_entries", ["git init -q", *BASE, "git update-index --assume-unchanged a.txt",
                         "git update-index --skip-worktree dir/b.txt",
                         "echo hidden > a.txt", "echo hidden > dir/b.txt"], [
    op("resolveCleanHead"),
    *turn(["echo again > a.txt", "echo again > dir/b.txt"]),
])
case("sparse_checkout", ["git init -q", "mkdir in out && echo i > in/i && echo o > out/o",
                         "echo r > root", "git add -A && git commit -qm base",
                         "git sparse-checkout set --cone in >/dev/null"], [
    op("resolveCleanHead"),
    *turn(["echo changed > in/i", "echo n > in/n"]),
])
case("crlf_and_symlinks", ["git init -q", "git config core.autocrlf true",
                           "printf 'a\\r\\nb\\r\\n' > crlf.txt", "ln -s crlf.txt link",
                           "echo x > run.sh", "git add -A && git commit -qm base"],
     turn(["printf 'a\\nc\\n' > crlf.txt", "rm link && ln -s run.sh link", "chmod +x run.sh"]))
case("linked_worktree", ["git init -q ../main && cd ../main", *BASE,
                         "git worktree add -q ../repo -b wt 2>/dev/null"], [
    op("detectRepository"), *turn(CHANGE),
])
case("restore_recreates", ["git init -q", "mkdir only && echo a > only/a",
                           "git add -A && git commit -qm base"], [
    capture(ONE),
    sh("rm a", "printf 'x\\n' > .gitignore", "echo x > x", "mkdir deep && echo n > deep/n"),
    restore(ONE),
    SNAPSHOT,
], cwd="repo/only")
case("index_locked", ["git init -q", *BASE, "echo c >> a.txt", "touch .git/index.lock"], [
    capture(ONE),
    restore(ONE),
    SNAPSHOT,
])
case("not_a_repository", [], [
    op("detectRepository"),
    capture(ONE),
    op("resolveCleanHead"),
    op("listWorkspaceFiles"),
    op("listRemotes"),
    op("hasCheckpointRef", checkpointRef=ONE),
    op("initRepository"),
    op("detectRepository"),
    {"op": "detectRepository", "cwd": "repo/.git"},
])
case("bare_and_remotes", [
    "git init -q --bare ../bare.git", "git init -q",
    "git remote add origin ../bare.git", "git remote add 'up stream' 'https://example.com/a b.git'",
    "git remote set-url --push origin ssh://example.com/push.git",
    "git config remote.filtered.url https://example.com/f.git",
    "git config remote.filtered.promisor true",
    "git config remote.filtered.partialclonefilter blob:none",
], [
    op("listRemotes"),
    {"op": "detectRepository", "cwd": "bare.git"},
    {"op": "detectRepository", "cwd": "missing"},
])

# Worktrees. "$WT0" is the folder of the case's first created worktree, and so on.
WT = op("worktreeSnapshot")


def create(ref, new=None, **more):
    if new:
        more["newRefName"] = new
    return op("createWorktree", refName=ref, **more)


def remove(path, **more):
    return op("removeWorktree", path=path, **more)


MAIN = ["git init -q", *BASE, "git branch feature/x"]

case("worktree_new_branch", MAIN, [
    create("main", "t3/0a1b2c3d", baseRefName="main"),
    WT,
    create("main", "t3/0a1b2c3d", baseRefName="main"),
    create("main"),
    create("feature/x"),
    create("HEAD~0", "from-revision", baseRefName="HEAD"),
    create("nope", "never"),
    create("main", "-x"),
    create("--detach"),
    op("listWorktreePaths"),
    WT,
])
case("worktree_folder_names", MAIN, [
    create("main", "feature/ünïcode-a-very-long-branch-name-€€€€"),
    create("main", "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p"),
    create("main", "relative", path="../custom/here"),
    create("main", "reused"),
    remove("$WT3", force=True),
    op("deleteLocalBranch", refName="reused", force=True),
    sh("mkdir -p \"$WT3\""),
    create("main", "reused"),
    WT,
])
case("worktree_settings", MAIN, [
    create("main", "elsewhere", options={"worktreesDirectory": "$ROOT/elsewhere"}),
    create("main", "at-home", options={"worktreesDirectory": "~/trees"}),
    create("main", "relative", options={"worktreesDirectory": "rel/trees"}),
    create("main", "at-root", options={"worktreesDirectory": "/"}),
    WT,
])
case("worktree_subfolder", [*MAIN, "mkdir scratch && echo x > scratch/x.txt"], [
    {"op": "createWorktree", "cwd": "repo/scratch",
     "input": {"refName": "main", "newRefName": "from-untracked"}},
    {"op": "createWorktree", "cwd": "repo/dir",
     "input": {"refName": "main", "newRefName": "from-package"}},
    WT,
])
case("worktree_hooks", [
    *MAIN,
    "printf '#!/bin/sh\\necho hook >&2\\nexit 1\\n' > .git/hooks/post-checkout",
    "chmod +x .git/hooks/post-checkout",
], [
    create("main", "hooked"),
    WT,
])
case("worktree_sparse", [
    *MAIN,
    "mkdir big && echo big > big/file",
    "printf '/*\\n!/big/\\n' > patterns",
    "echo '// sparse\\n{ \"worktreeSparsePatternsPath\": \"./patterns\", }' > t3.json",
    "git add -A && git commit -qm sparse",
    "git checkout -q -b broken",
    "echo '{ \"worktreeSparsePatternsPath\": \"gone\" }' > t3.json",
    "git commit -qam broken",
    "git checkout -q -b invalid",
    "echo '{ \"worktreeSparsePatternsPath\": \"patterns\", \"scripts\": 1 }' > t3.json",
    "git commit -qam invalid",
    "git checkout -q main",
], [
    create("main", "sparse"),
    create("broken", "from-broken"),
    create("invalid", "from-invalid"),
    create("-"),
    WT,
])
case("worktree_remote", [
    "git init -q --bare ../origin.git",
    "git init -q", *BASE,
    "git remote add origin ../origin.git",
    "git push -q origin main",
    "git push -q origin main:shared",
    "git fetch -q origin",
    "git branch -q --set-upstream-to=origin/main main",
    "git branch local-only",
    "git remote add fork ../origin.git",
    "git fetch -q fork",
], [
    create("origin/main", "t3/aaaa1111", baseRefName="origin/main"),
    create("shared", "from-short", baseRefName="shared"),
    create("fork/shared", "from-fork", baseRefName="fork/shared"),
    op("resolveWorktreeBaseRemote", refName="main"),
    op("resolveWorktreeBaseRemote", refName="local-only"),
    op("resolveWorktreeBaseRemote", refName="fork/shared"),
    op("resolveWorktreeBaseRemote", refName="HEAD"),
    op("resolveWorktreeBaseRemote", refName="HEAD~1"),
    op("resolveWorktreeBaseRemote", refName="origin/HEAD"),
    sh(
        "git clone -q ../origin.git ../other",
        "cd ../other && echo upstream > up.txt && git add -A && git commit -qm upstream",
        "git push -q origin main",
    ),
    op("fetchWorktreeBaseCommit", refName="main"),
    op("fetchWorktreeBaseCommit", refName="never-pushed"),
    op("resolveRemoteTrackingCommit", refName="main", fallbackRemoteName="origin"),
    op("resolveRemoteTrackingCommit", refName="fork/shared", fallbackRemoteName="origin"),
    op("resolveRemoteTrackingCommit", refName="nope", fallbackRemoteName="origin"),
    sh("git remote set-url origin ../nowhere.git"),
    op("fetchWorktreeBaseCommit", refName="main"),
    WT,
])
case("worktree_remove", MAIN, [
    create("main", "dirty"),
    create("main", "locked"),
    create("main", "gone"),
    create("main", "stale"),
    sh(
        "echo change >> \"$WT0/a.txt\"",
        "git worktree lock \"$WT1\"",
        "rm -rf \"$WT2\"",
        "rm -rf \"$WT3\"",
        "mkdir ../plain && ln -s \"$WT0\" ../alias",
    ),
    remove("$WT0"),
    remove("$WT1"),
    remove("$WT1", force=True),
    sh("git worktree unlock \"$WT1\" && git worktree lock --reason 'keep me' \"$WT1\""),
    remove("$WT1"),
    sh(
        "git worktree unlock \"$WT1\"",
        "git worktree lock --reason t3-create-0a1b2c3d-0a1b-4a1b-8a1b-0a1b2c3d4e5f \"$WT1\"",
    ),
    remove("$WT1"),
    remove("$ROOT/plain"),
    remove("$ROOT/repo"),
    remove("$WT2"),
    remove("$WT2"),
    op("pruneWorktrees"),
    sh("echo new > \"$WT0/untracked.txt\" && git -C \"$WT0\" checkout -q a.txt"),
    remove("$WT0"),
    remove("$ROOT/alias", allowUntracked=True),
    WT,
])
# git-annex leaves a symlink to the admin directory where git wrote `.git`.
ANNEXED = 'd=$(sed "s/^gitdir: //" "{0}/.git") && rm "{0}/.git" && ln -s "$d" "{0}/.git"'
case("worktree_annexed", MAIN, [
    create("main", "kept"),
    create("main", "removed"),
    sh(ANNEXED.format("$WT0"), ANNEXED.format("$WT1"), "echo new > \"$WT0/untracked.txt\""),
    remove("$WT0"),
    # A kept worktree has its link again.
    sh("test -L \"$WT0/.git\" && git branch still-a-link"),
    remove("$WT1"),
    remove("$WT0", force=True),
    op("listWorktreePaths"),
    WT,
])
case("worktree_force_remove", MAIN, [
    create("main", "dirty"),
    sh("echo change >> \"$WT0/a.txt\" && echo new > \"$WT0/new.txt\""),
    remove("$WT0", force=True),
    WT,
])
SUBMODULES = [
    "git init -q ../inner && (cd ../inner && echo inner > inner.txt && git add -A && git commit -qm inner)",
    "git init -q ../lib && (cd ../lib && echo lib > lib.txt && git add -A && git commit -qm lib)",
    "(cd ../lib && git submodule --quiet add ../inner inner >/dev/null 2>&1 && git commit -qm nested)",
    "git init -q", *BASE,
    "git submodule --quiet add ../lib lib >/dev/null 2>&1",
    "git submodule --quiet add ../inner 'od[d]' >/dev/null 2>&1",
    "git add -A && git commit -qm modules",
]
case("worktree_submodules", [
    *SUBMODULES,
    "git checkout -q -b off",
    "echo '{ \"worktreeSubmodules\": \"none\" }' > t3.json",
    "git add t3.json && git commit -qm off",
    "git checkout -q main",
], [
    create("main", "recursive"),
    create("main", "shallow", options={"submodules": "top-level"}),
    create("off", "disabled"),
    create("off", "forced", options={"submodules": "recursive"}),
    WT,
    remove("$WT0"),
    remove("$WT2"),
    remove("$WT0", force=True),
    WT,
])
case("worktree_branches", [
    *MAIN,
    "git branch t3/0a1b2c3d",
    "git branch t3-fix",
    "git branch Taken",
    "git branch nested/child",
    "git branch merged",
    "git checkout -q -b unmerged && git commit -q --allow-empty -m ahead && git checkout -q main",
    "git branch t3/11111111 && git branch t3/22222222 && git branch t3/33333333",
    "git branch t3/44444444 && git branch t3/55555555",
], [
    op("renameBranch", oldBranch="t3/11111111", newBranch="t3-fix"),
    op("renameBranch", oldBranch="t3/22222222", newBranch="taken"),
    op("renameBranch", oldBranch="t3/33333333", newBranch="nested"),
    op("renameBranch", oldBranch="t3/44444444", newBranch="feature/x/deeper"),
    op("renameBranch", oldBranch="t3/55555555", newBranch="t3-fix", exactName=True),
    op("renameBranch", oldBranch="merged", newBranch="merged"),
    op("renameBranch", oldBranch="missing", newBranch="other"),
    op("deleteLocalBranch", refName="unmerged"),
    op("deleteLocalBranch", refName="unmerged", force=True),
    op("deleteLocalBranch", refName="merged"),
    op("deleteLocalBranch", refName="main", force=True),
    WT,
])
case("worktree_no_repository", [], [
    create("main", "nowhere"),
    op("listWorktreePaths"),
    op("pruneWorktrees"),
])

NAMES = [
    "", "  ", "Fix the Login Bug", "fix/the--login//bug", "'quoted' \"name\" `tick`",
    "...leading/_ and trailing-_./", "Tìm kiếm Ünïcode Đường Łódź Øre straße ŉ Ŀ",
    "日本語 branch", "ß" * 70, "a" * 70, "a" * 63 + "-b", "UPPER/CASE Name",
    "feat: add (parens) & stuff!", "t3/0a1b2c3d", "T3-0A1B2C3D", "t3code/0a1b2c3d",
    "t3code/0a1b2c3d-0a1b-4a1b-8a1b-0a1b2c3d4e5f", "t3/0a1b2c3", "  t3/0a1b2c3d  ",
    "origin/feature/x", "/x", "x/", "İstanbul ﬁx", "\u00a0nbsp\ufeff", "ΟΔΟΣ",
]
case("branch_names", [], [op("naming", names=NAMES)])

# The git panel. `origin/HEAD` is set by hand, as only newer git makes it on fetch.
ORIGIN = [
    "git init -q --bare ../origin.git",
    "git init -q", *BASE,
    "seq 1 50 > long.txt && echo same > same.txt && git add -A && git commit -qm long",
    "git remote add origin ../origin.git",
    "git push -q -u origin main",
    "git remote set-head origin main",
]
PUSHED_ELSEWHERE = (
    "git clone -q ../origin.git ../other && (cd ../other && echo up > up.txt && "
    "git add -A && git commit -qm upstream && git push -q)"
)
DIRTY = [
    "echo staged > staged.txt && git add staged.txt",
    "echo more >> dir/b.txt && git add dir/b.txt && echo again >> dir/b.txt",
    "git mv long.txt 'moved long.txt' && echo tail >> 'moved long.txt'",
    "printf 'a\\000b' > nul.bin && git add nul.bin",
    "printf 'x\\n' >> a.txt",
    "echo u > 'new file.txt' && mkdir u && echo 1 > u/1 && echo 2 > u/2",
    "echo k > Zeta.txt && echo e > émoji.txt && echo l > x.log",
    "touch -d '2001-01-01' same.txt",
]


def local(**options):
    return op("statusDetailsLocal", options=options)


def remote(**options):
    return op("statusDetailsRemote", options=options)


BOTH = [local(), remote(), op("statusDetails")]
QUIET = {"refreshUpstream": False}

case("status_tracked", [
    *ORIGIN, PUSHED_ELSEWHERE, "echo local >> a.txt && git commit -qam local", *DIRTY,
], [
    remote(**QUIET),
    local(),
    op("statusDetails"),
    remote(),
    local(includeDivergence=False),
    local(includeNumstat=False),
    SNAPSHOT,
])
case("status_new_branch", [
    *ORIGIN,
    "git checkout -q -b feature",
    "echo one > one.txt && git add -A && git commit -qm one",
    "echo two > two.txt && git add -A && git commit -qm two",
    "git branch stacked && git checkout -q stacked",
    "echo three > three.txt && git add -A && git commit -qm three",
], [
    *BOTH,
    remote(includeAheadOfDefault=False),
    sh("git config branch.stacked.t3-merge-base feature"),
    *BOTH,
    sh("git config branch.stacked.gh-merge-base main", "git config --unset branch.stacked.t3-merge-base"),
    remote(),
    sh("git config branch.stacked.t3-merge-base-ref refs/heads/feature"),
    remote(),
    sh("git config branch.stacked.t3-merge-base-ref refs/remotes/origin/main"),
    remote(),
])
case("status_gone_upstream", [
    *ORIGIN,
    "git checkout -q -b feature && echo f > f.txt && git add -A && git commit -qm f",
    "git push -q -u origin feature",
    "git push -q origin --delete feature",
], BOTH)
case("status_local_upstream", [
    "git init -q", *BASE,
    "git checkout -q -b feature && git branch -q --set-upstream-to=main",
    "echo f > f.txt && git add -A && git commit -qm f",
], BOTH)
case("status_no_remote", ["git init -q", *BASE], [
    *BOTH,
    sh("git checkout -q -b feature && echo f > f.txt && git add -A && git commit -qm f"),
    *BOTH,
    sh("git checkout -q --detach"),
    *BOTH,
])
case("status_first_remote", [
    "git init -q --bare ../fork.git",
    "git init -q", *BASE,
    "git remote add fork ../fork.git",
    "git push -q fork main:trunk",
    "git remote set-head fork trunk",
    "git checkout -q -b feature && echo f > f.txt && git add -A && git commit -qm f",
], BOTH)
case("status_remote_head", [
    *ORIGIN,
    "git push -q origin main:next",
    "git -C ../origin.git symbolic-ref HEAD refs/heads/next",
], [remote(), remote(), local()])
case("status_unborn", ["git init -q", "echo a > a.txt && git add a.txt", "echo b > b.txt"], BOTH)
case("status_unborn_tracking", [
    "git init -q --bare ../origin.git",
    "git init -q ../seed && (cd ../seed && echo s > s.txt && git add -A && git commit -qm seed && git push -q ../origin.git main)",
    "git init -q",
    "git remote add origin ../origin.git",
    "git fetch -q origin",
    "git remote set-head origin main",
    "git config branch.main.remote origin && git config branch.main.merge refs/heads/main",
], BOTH)
case("status_marker_branch", ["git init -q", *BASE, "git checkout -q -b '(detached)'"], BOTH)
case("status_untracked_hidden", [
    "git init -q", *BASE, "git config status.showUntrackedFiles no", *CHANGE,
], [local()])
case("status_conflict", ["git init -q", *MERGE[1:]], [local()])
case("status_subdirectory", ["git init -q", *BASE, *CHANGE], [
    local(), sh("echo z > z.txt"), local(),
], cwd="repo/dir")
case("status_index_locked", ["git init -q", *BASE, "touch .git/index.lock"], [local(), remote()])
case("status_no_repository", [], [*BOTH, sh("true")])
case("status_missing_folder", [], BOTH, cwd="nowhere")

# The totals of the whole branch, work tree included.
TOTALS = local(includeBranchChanges=True)
WORK = "printf 'x\\ny\\n' >> a.txt && echo u > 'new file.txt' && mkdir u && echo 1 > u/1 && printf 'a\\n\\n' > u/2 && echo l > x.log"
case("status_totals", [
    *ORIGIN,
    "git checkout -q -b feature",
    "printf 'f1\\nf2\\n' > f.txt && git rm -q dir/b.txt && git mv long.txt moved.txt && echo tail >> moved.txt && git add -A && git commit -qm one",
    PUSHED_ELSEWHERE, "git fetch -q",
], [
    TOTALS,
    sh(WORK),
    TOTALS,
    sh("echo staged > staged.txt && git add staged.txt && git rm -q --cached a.txt"),
    TOTALS,
    sh("git add -A && git commit -qm two"),
    TOTALS,
    sh("git checkout -q main"),
    TOTALS,
    sh("echo here >> a.txt && git commit -qam here"),
    TOTALS,
    sh("git checkout -q --detach"),
    TOTALS,
    sh("echo more >> a.txt"),
    TOTALS,
    SNAPSHOT,
])
case("status_totals_configured_base", [
    "git init -q", *BASE,
    "git checkout -q -b middle && echo m > m.txt && git add -A && git commit -qm middle",
    "git checkout -q -b top && echo t > t.txt && git add -A && git commit -qm top",
], [
    TOTALS,
    sh("git config branch.top.t3-merge-base middle"),
    TOTALS,
    sh("git config branch.top.gh-merge-base nowhere", "git config --unset branch.top.t3-merge-base"),
    TOTALS,
])
case("status_totals_unrelated", [
    "git init -q", *BASE,
    "git checkout -q --orphan alone && git add -A && git commit -qm alone && echo z > z.txt",
], [TOTALS])
case("status_totals_unborn", [
    "git init -q", "echo a > a.txt && git add a.txt", "printf 'b\\nc\\n' > b.txt",
], [TOTALS])
case("status_totals_many_roots", [
    "git init -q", *BASE, "git checkout -q -b feature",
    "for n in $(seq 1 130); do echo $n > r$n.txt; done",
], [TOTALS])
case("status_totals_subdirectory", ["git init -q", *BASE, *CHANGE, "echo z > z.txt"], [TOTALS], cwd="repo/dir")



# The branch picker. Commit dates order the list.
def dated(seconds, message):
    return f"git add -A && GIT_COMMITTER_DATE='{seconds} +0000' git commit -qm {message}"


def refs(cwd=None, **input):
    step = op("listRefs", **input)
    if cwd:
        step["cwd"] = cwd
    return step


SNAPSHOT_REFS = op("refSnapshot")

case("list_refs", [
    *ORIGIN,
    "git branch old && git branch Zed && git branch \u00e9clair",
    f"git checkout -qb feature/Login && echo l > l.txt && {dated(1700000200, 'login')}",
    "git push -q origin feature/Login",
    f"git checkout -qb zeta main && echo z > z.txt && {dated(1700000100, 'zeta')}",
    "git push -qu origin zeta",
    "git checkout -q main",
    "git push -q origin main:only-remote",
    "git tag feature/Login",
    "git update-ref refs/t3/orchestration-v2/checkpoints/scope/ordinal/1 HEAD",
    "git remote add team/fork ../origin.git && git fetch -q team/fork",
    "git worktree add -q ../wt-side -b side",
    "git worktree add -q ../wt-rebase -b rebasing",
    "git -C ../wt-rebase rebase -q -x false HEAD~1 >/dev/null 2>&1 || true",
    "git worktree add -q ../wt-bisect -b bisecting",
    "git -C ../wt-bisect bisect start >/dev/null && git -C ../wt-bisect checkout -q --detach",
    "git worktree add -q ../wt-gone -b gone && rm -rf ../wt-gone",
], [
    refs(),
    refs(refKind="local"),
    refs(refKind="remote"),
    refs(includeMatchingRemoteRefs=True),
    refs(includeMatchingRemoteRefs=True, refKind="remote"),
    refs(query="LOGIN"),
    refs(query="\u00c9CL"),
    refs(query="o", limit=3),
    refs(query="o", limit=3, cursor=3),
    refs(limit=2, cursor=4),
    refs(cursor=100),
    refs(cwd="wt-side"),
    refs(cwd="wt-rebase"),
    refs(cwd="wt-bisect"),
    refs(cwd="repo/dir", limit=1),
    SNAPSHOT_REFS,
    sh("git branch later"),
    refs(query="later"),
    refs(query="later", refresh=True),
    sh("git checkout -q -b made-outside"),
    refs(refKind="local"),
    sh("git branch later2"),
    refs(query="later2"),
    refs(query="later2", refresh=True),
    refs(refresh=True, refKind="local"),
    SNAPSHOT_REFS,
    refs(refKind="local"),
    sh("git checkout -q --detach"),
    refs(refKind="local"),
    sh("git checkout -q --orphan unborn"),
    refs(limit=3),
])
case("list_refs_first_remote", [
    "git init -q --bare ../fork.git",
    "git init -q", *BASE,
    "git remote add fork ../fork.git",
    "git push -q fork main:trunk main:main",
    "git remote set-head fork trunk",
    "git branch trunk",
], [refs()])
case("list_refs_origin_without_head", [
    "git init -q --bare ../origin.git",
    "git init -q", *BASE,
    "git remote add origin ../origin.git",
    "git push -q origin main main:topic",
    "git checkout -qb other",
], [refs(), refs(refKind="remote")])
case("list_refs_unborn", ["git init -q"], [refs(), SNAPSHOT_REFS])
case("list_refs_bare", [
    "git init -q", *BASE, "git branch topic",
    "git clone -q --bare . ../bare.git",
], [refs(cwd="bare.git"), {**SNAPSHOT_REFS, "cwd": "bare.git"}])
case("list_refs_no_repository", [], [refs(), SNAPSHOT_REFS])
case("list_refs_missing_folder", [], [refs()], cwd="nowhere")

# Switching and creating branches.
def switch(name):
    return op("switchRef", refName=name)


def make(name, **input):
    return op("createRef", refName=name, **input)


BRANCHES = [
    *ORIGIN,
    "git push -q origin main:remote-only main:nested/name main:both main:taken main:mine-elsewhere",
    "git checkout -qb changed && echo changed > a.txt && git commit -qam changed && git checkout -q main",
    "git branch both && git branch --no-track taken",
    "git branch -q --track mine origin/mine-elsewhere",
    "git remote add team/fork ../origin.git && git fetch -q team/fork",
    "git tag v1 HEAD~1",
]

case("switch_ref", BRANCHES, [
    refs(refKind="local"),
    switch("origin/remote-only"),
    refs(refKind="local"),
    WT,
    switch("main"),
    switch("origin/remote-only"),
    switch("origin/nested/name"),
    switch("origin/mine-elsewhere"),
    switch("origin/both"),
    switch("origin/taken"),
    switch("team/fork/main"),
    switch("team/fork/remote-only"),
    switch("team/fork/nested/name"),
    switch("nope"),
    switch("v1"),
    switch("-"),
    switch("HEAD~1"),
    switch("main"),
    switch("-x"),
    sh("echo dirty >> a.txt"),
    switch("changed"),
    sh("git checkout -q -- a.txt"),
    switch("changed"),
    WT,
])
case("create_ref", BRANCHES, [
    refs(refKind="local"),
    make("new/one"),
    refs(refKind="local"),
    make("new/one"),
    make("new"),
    make("two", switchRef=True),
    make("-bad"),
    make("bad..name"),
    sh("git config branch.autoSetupMerge always"),
    make("from-two"),
    sh("echo dirty >> a.txt && git checkout -q changed 2>/dev/null; true"),
    make("switched-dirty", switchRef=True),
    op("listLocalBranchNames"),
    WT,
])

HOOKS = op("pushHooks")
SHIM = r"""printf '#!/usr/bin/env sh\n. "$(dirname "$0")/h"'"""


def hook(path, says="one"):
    """A hook file Git may execute."""
    return sh(f"printf '#!/bin/sh\\necho {says}\\n' > {path}", f"chmod +x {path}")


case("push_hook_files", ["git init -q", *BASE], [
    HOOKS,
    sh("mkdir -p .git/hooks", "printf '#!/bin/sh\\n' > .git/hooks/pre-push"),
    HOOKS,
    sh("chmod +x .git/hooks/pre-push"),
    HOOKS,
    hook(".git/hooks/reference-transaction"),
    hook(".git/hooks/pre-commit"),
    HOOKS,
    sh("git config core.hooksPath /dev/null"),
    HOOKS,
    # husky: the shim, the runner it sources and the script one folder up.
    sh("mkdir -p .husky/_", "git config core.hooksPath .husky/_",
       f"{SHIM} > .husky/_/pre-push", "chmod +x .husky/_/pre-push"),
    HOOKS,
    sh("echo 'runs it' > .husky/_/h", "echo 'echo script' > .husky/pre-push"),
    HOOKS,
    sh("""printf '\\357\\273\\277#!/usr/bin/env sh\\r\\n. "$(dirname "$0")/h"\\r\\n\\n' > .husky/_/pre-push"""),
    HOOKS,
    hook(".husky/_/pre-push", "no shim"),
    HOOKS,
    sh("mkdir -p dir/pre-push", "git config core.hooksPath dir"),
    HOOKS,
    # Kept in a linked worktree's checkout.
    sh("git config core.hooksPath .husky", "git worktree add -q -b topic ../wt",
       "mkdir -p ../wt/.husky"),
    hook("../wt/.husky/pre-push", "in the worktree"),
    {**HOOKS, "cwd": "wt"},
])

case("push_hook_configuration", ["git init -q", *BASE], [
    sh("git config hook.lint.command 'npm run lint'"),
    HOOKS,
    sh("git config hook.lint.event pre-commit"),
    HOOKS,
    sh("git config --add hook.lint.event pre-push"),
    HOOKS,
    sh("git config hook.lint.enabled false"),
    HOOKS,
    sh("git config hook.lint.enabled yes"),
    HOOKS,
    sh("git config --add hook.lint.event ''"),
    HOOKS,
    sh("git config --add hook.lint.event reference-transaction"),
    HOOKS,
    sh("git config hook.pre-push.enabled false"),
    HOOKS,
    sh("""printf '[hook "Audit é"]\\n\\tcommand = sh -c \\"say \\\\\\"hi\\\\\\"\\"\\n\\tevent = reference-transaction\\n\\tevent = pre-push\\n' > ../more.conf""",
       "git config include.path ../../more.conf"),
    HOOKS,
    hook(".git/hooks/pre-push"),
    HOOKS,
])

data = {
    "gitconfig": [
        "[user]", "name = Test", "email = test@example.com",
        "[init]", "defaultBranch = main",
        "[protocol \"file\"]", "allow = always",
        "[advice]", "detachedHead = false",
    ],
    "cases": cases,
}
path = pathlib.Path(__file__).with_name("cases.json")
path.write_text(json.dumps(data, indent=1, ensure_ascii=False) + "\n")
