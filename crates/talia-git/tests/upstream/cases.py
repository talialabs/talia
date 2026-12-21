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
