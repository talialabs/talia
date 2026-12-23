//! Work that only a worktree has. Both ways to remove one, the user's "Delete
//! the worktree too?" and the storage cleanup, are held against this one list,
//! so that neither misses what the other knows.

use std::path::Path;

use anyhow::Result;
use serde_json::json;
use talia_kernel::WorktreeRemoval;

use crate::cleanup::{due, own, server};
use crate::guard::removed;
use crate::task_losses::{REMOVE_ALL, shop};

/// What is done in the worktree, a file that would be lost with it, and what
/// the user and the report are told.
const LOSSES: &[(&str, &str, &str, &str)] = &[
    (
        "echo work > work",
        "work",
        "changes that are not committed",
        "has uncommitted changes (1 file)",
    ),
    (
        "touch \"$(git rev-parse --git-dir)/MERGE_HEAD\"",
        "a",
        "a merge, rebase, cherry-pick, revert or bisect that is not finished",
        "repository or branch changed",
    ),
    (
        // The first of several picks was resolved, and the others are to come.
        "git checkout -q -b other; \
         for it in c d e; do echo other > $it; git add $it; git commit -q -m $it; done; \
         git checkout -q feature; echo mine > c; git add c; git commit -q -m mine; \
         git cherry-pick other~2 other~1 other > /dev/null 2>&1 || true; \
         echo both > c; git add c; git commit -q -m both; \
         cd \"$(git rev-parse --git-dir)\"; test -e sequencer; test ! -e CHERRY_PICK_HEAD",
        "a",
        "a merge, rebase, cherry-pick, revert or bisect that is not finished",
        "repository or branch changed",
    ),
    (
        "git checkout -q --detach; git commit -q --allow-empty -m only-here; \
         git checkout -q feature",
        "a",
        "1 commit that is on no branch, only in `git reflog`",
        "has commits that are on no branch, only in `git reflog`",
    ),
    (
        // Files where a submodule belongs that was never checked out.
        "commit=$(git rev-parse HEAD); mkdir -p vendor/s; \
         git update-index --add --cacheinfo 160000,$commit,vendor/s; git commit -q -m link; \
         echo work > vendor/s/work; test -z \"$(git status --porcelain --ignore-submodules=none)\"",
        "vendor/s/work",
        "files in the folder of a submodule (vendor/s)",
        "submodule has local files",
    ),
    (
        // Removed with it, a submodule's commits are nowhere.
        "git init -q ../sub; git -C ../sub commit -q --allow-empty -m 1; \
         git -c protocol.file.allow=always submodule --quiet add ../sub sub; \
         git -C sub commit -q --allow-empty -m only-here; git add sub; git commit -q -m sub",
        "sub/.git",
        "a submodule that cannot go with it (`sub`: submodule has commits not on a remote-tracking ref)",
        "submodule has commits not on a remote-tracking ref",
    ),
    (
        "mkdir ignored; git worktree add -q -b inner ignored/inner; echo work > ignored/inner/a; \
         test -z \"$(git status --porcelain)\"",
        "ignored/inner/a",
        "another repository or worktree inside it",
        "contains a nested Git repository",
    ),
    (
        "mkdir ignored; git clone -q . ignored/clone; echo work > ignored/clone/a",
        "ignored/clone/a",
        "another repository or worktree inside it",
        "contains a nested Git repository",
    ),
    // On a Mac's disk git opens these too. A file that names the repository: a
    // folder of that name is told by what is in it as well.
    (
        "mkdir ignored; git clone -q --separate-git-dir=\"$PWD/../apart\" . ignored/clone; \
         mv ignored/clone/.git ignored/clone/.GIT; echo work > ignored/clone/a",
        "ignored/clone/a",
        "another repository or worktree inside it",
        "contains a nested Git repository",
    ),
    (
        "mkdir ignored; git clone -q --separate-git-dir=\"$PWD/../apart\" . ignored/clone; \
         mv ignored/clone/.git ignored/clone/.Git; echo work > ignored/clone/a",
        "ignored/clone/a",
        "another repository or worktree inside it",
        "contains a nested Git repository",
    ),
    (
        "mkdir -p ignored/bare/Objects ignored/bare/REFS; echo work > ignored/bare/head",
        "ignored/bare/head",
        "another repository or worktree inside it",
        "contains a nested Git repository",
    ),
    (
        "git update-index --skip-worktree a; echo work > a; test -z \"$(git status --porcelain)\"",
        "a",
        "a file whose changes git was told to ignore (a)",
        "has files that git status does not check (a)",
    ),
    (
        "git update-index --assume-unchanged a; echo work > a; test -z \"$(git status --porcelain)\"",
        "a",
        "a file whose changes git was told to ignore (a)",
        "has files that git status does not check (a)",
    ),
    (
        // The change is only in the worktree's git folder.
        "git commit -q --allow-empty -m two; echo work > a; \
         GIT_SEQUENCE_EDITOR='perl -pi -e \"print qq(break\\n) if \\$. == 1\"' git rebase -q -i --autostash HEAD~1 > /dev/null 2>&1; \
         test -z \"$(git status --porcelain)\"; \
         test -f \"$(git rev-parse --git-dir)/rebase-merge/autostash\"",
        "a",
        "a merge, rebase, cherry-pick, revert or bisect that is not finished",
        "repository or branch changed",
    ),
    (
        // Names that are no UTF-8, which git's output does not show as they are.
        "f=$'caf\\xe9'; echo 1 > \"$f\"; git add .; git commit -q -m f; \
         git update-index --skip-worktree \"$f\"; echo work > \"$f\"; \
         test -z \"$(git status --porcelain)\"",
        "a",
        "a file whose changes git was told to ignore (caf\u{FFFD})",
        "has files that git status does not check (caf\u{FFFD})",
    ),
    (
        "f=$'caf\\xe9'; echo 1 > \"$f\"; git add .; git commit -q -m f; \
         git update-index --assume-unchanged \"$f\"; echo work > \"$f\"; \
         test -z \"$(git status --porcelain)\"",
        "a",
        "a file whose changes git was told to ignore (caf\u{FFFD})",
        "has files that git status does not check (caf\u{FFFD})",
    ),
    (
        "f=$'v\\xe9'; commit=$(git rev-parse HEAD); mkdir \"$f\"; \
         git update-index --add --cacheinfo \"160000,$commit,$f\"; git commit -q -m link; \
         echo work > \"$f/work\"; test -z \"$(git status --porcelain --ignore-submodules=none)\"",
        "a",
        "files in the folder of a submodule (v\u{FFFD})",
        "submodule has local files",
    ),
    (
        "touch \"$(git rev-parse --git-dir)/index.lock\"",
        "a",
        "a git command that is not finished (its `index.lock` is there)",
        "Git index is locked",
    ),
    (
        // A monitor that says of every change that there is none.
        "printf '#!/bin/sh\\nprintf \"1\\\\0\"\\n' > ../monitor; chmod +x ../monitor; \
         git config core.fsmonitor \"$PWD/../monitor\"; git update-index --fsmonitor; \
         git status > /dev/null; echo work > a; test -z \"$(git status --porcelain)\"",
        "a",
        "changes that are not committed",
        "has uncommitted changes (1 file)",
    ),
];

/// Those a Mac can hold: its disk takes no name that is not UTF-8.
fn losses()
-> impl Iterator<Item = &'static (&'static str, &'static str, &'static str, &'static str)> {
    let of_bytes = |work: &str| work.contains("\\xe9");
    LOSSES
        .iter()
        .filter(move |(work, ..)| !(cfg!(target_os = "macos") && of_bytes(work)))
}

#[tokio::test]
async fn keep_a_worktree_from_the_user_and_from_the_cleanup() -> Result<()> {
    for (work, file, told, reported) in losses() {
        let server = server().await?;
        let path = own(&server, "wt");
        server.sh(&format!("cd {path}; {work}"))?;
        let there = || Path::new(&path).join(file).exists();
        assert!(there(), "{work}");

        let refused = removed(&server, "../base/worktrees/repo/wt").await;
        let expected = format!(
            "The worktree has {told}. If you do not need that, remove it with \
             `git worktree remove --force`."
        );
        assert_eq!(refused, Some(expected), "{work}");
        assert!(there(), "{work}");

        let outcome = server.cleanup.remove(due(&server, &path)).await;
        let (WorktreeRemoval::Kept(reason) | WorktreeRemoval::Failed(reason)) = outcome else {
            panic!("{work}: {outcome:?}");
        };
        assert_eq!(reason, *reported, "{work}");
        assert!(there(), "{work}");
    }
    Ok(())
}

/// Work in a task folder that only the folder has: whether it is a plain
/// folder's, what is done there, and what would be lost.
const TASK_FOLDER_LOSSES: &[(bool, &str, &str)] = &[
    (false, "echo plan > plan.md", "plan.md"),
    (
        false,
        "git checkout -q --detach; git commit -q --allow-empty -m only-here",
        ".git",
    ),
    (
        false,
        "touch \"$(git rev-parse --git-dir)/MERGE_HEAD\"",
        ".git",
    ),
    (
        false,
        "echo scratch/ >> \"$(git rev-parse --git-common-dir)/info/exclude\"; \
         git init -q scratch; echo work > scratch/a",
        "scratch/a",
    ),
    // Beside the checkouts.
    (true, "echo notes > notes.txt", "notes.txt"),
];

/// The project's remove command takes the whole task folder, so it runs only
/// when nothing would be lost with that.
#[tokio::test]
async fn keep_a_task_folder_from_the_projects_command() -> Result<()> {
    for (plain, work, file) in TASK_FOLDER_LOSSES {
        let shop = shop(*plain, &[("remove", REMOVE_ALL)]).await?;
        shop.server.sh(&format!("cd '{}'; {work}", shop.made))?;
        let exit = shop.remove().await;
        assert_eq!(exit["_tag"], "Failure", "{work}: {exit}");
        let there = Path::new(&shop.made).join(file).exists();
        assert!(there, "{work}");
        assert!(!shop.ran(), "{work}");
    }
    for plain in [false, true] {
        let shop = shop(plain, &[("remove", REMOVE_ALL)]).await?;
        let exit = shop.remove().await;
        assert_eq!(exit["_tag"], "Success", "{exit}");
        assert!(shop.ran() && !Path::new(&shop.made).exists());
    }
    Ok(())
}

/// Without `force` git's own check is all that is left for some of them.
#[tokio::test]
async fn also_when_nobody_forces_it() -> Result<()> {
    for (work, file, ..) in losses() {
        let server = server().await?;
        let path = own(&server, "wt");
        server.sh(&format!("cd {path}; {work}"))?;
        let payload = json!({ "cwd": format!("{}/repo", server.root), "path": path });
        let exit = server.call("vcs.removeWorktree", payload).await;
        assert_eq!(exit["_tag"], "Failure", "{work}");
        assert!(Path::new(&path).join(file).exists(), "{work}");
    }
    Ok(())
}

/// An empty folder of a submodule that was never checked out is what every
/// worktree of such a repository has.
#[tokio::test]
async fn a_submodule_without_files_is_none() -> Result<()> {
    for by_user in [true, false] {
        let server = server().await?;
        let path = own(&server, "wt");
        server.sh(&format!(
            "cd {path}; mkdir -p vendor/s; \
             git update-index --add --cacheinfo 160000,$(git rev-parse HEAD),vendor/s; \
             git commit -q -m link"
        ))?;
        if by_user {
            assert_eq!(removed(&server, "../base/worktrees/repo/wt").await, None);
        } else {
            let outcome = server.cleanup.remove(due(&server, &path)).await;
            let is_removed = matches!(outcome, WorktreeRemoval::Removed { .. });
            assert!(is_removed, "{outcome:?}");
        }
        assert!(!Path::new(&path).exists());
    }
    Ok(())
}
