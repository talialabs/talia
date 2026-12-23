//! The worktree that an undo needs and that is gone, or that a failed removal
//! left without its checkout.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use serde_json::json;
use talia_kernel::{FolderLease, MissingWorktree, ReplacedFolder, UndoAttempt, WorktreeLocked};
use talia_model::{CommandId, Thread, ThreadId};

use crate::fixture::Server;
use crate::restore::thread_at;

const TREE: &str = "other/worktrees/repo/one";

/// The branch `one` has `a.txt` and ignores `.env`.
async fn server() -> Result<Server> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; cd repo; echo one > a.txt; echo .env > .gitignore; git add -A; \
         git commit -qm one; git branch one",
    )?;
    server.project("project", "repo", &json!([])).await?;
    Ok(server)
}

/// What a removal left that could not delete everything.
fn leave_files(server: &Server) -> Result<()> {
    server.sh(&format!(
        "mkdir -p {TREE}/sub; cd {TREE}; echo changed > a.txt; echo key > .env; echo new > sub/new"
    ))
}

fn thread(server: &Server) -> Result<Thread> {
    thread_at("project", Some("one"), &format!("{}/{TREE}", server.root))
}

const UNDO: &str = "command:undo";

/// Of an undo that is not tried again.
pub fn only_attempt() -> UndoAttempt {
    attempt(UNDO, false)
}

fn attempt(request: &str, will_retry: bool) -> UndoAttempt {
    UndoAttempt {
        request_id: CommandId::new(request).expect("not empty"),
        will_retry,
    }
}

async fn made(
    server: &Server,
    missing: MissingWorktree,
) -> Result<Option<Box<dyn ReplacedFolder>>> {
    made_by(server, missing, only_attempt()).await
}

async fn made_by(
    server: &Server,
    missing: MissingWorktree,
    attempt: UndoAttempt,
) -> Result<Option<Box<dyn ReplacedFolder>>> {
    let lease = Some(Arc::new(FolderLease::new(())));
    let (thread, restores) = (thread(server)?, &server.restores);
    let made = restores.make_again_for_undo(&thread, missing, lease, attempt);
    made.await.map_err(|error| anyhow!("{error}"))
}

/// What the message of the undo `request` names, of one that failed or worked.
async fn named(server: &Server, request: &str, has_worked: bool) -> Result<Vec<String>> {
    let (thread, request) = (thread(server)?, CommandId::new(request)?);
    let restores = &server.restores;
    let kept = restores
        .kept_by_undos(&thread, &request, has_worked, 3)
        .await;
    assert_eq!(kept.more, 0);
    Ok(kept.named)
}

async fn found(server: &Server) -> Result<Option<MissingWorktree>> {
    let thread = thread(server)?;
    Ok(server.restores.missing_for_undo(&thread, true).await)
}

/// Where a folder is set aside.
fn aside(server: &Server) -> Result<Vec<PathBuf>> {
    let beside = Path::new(&server.root).join(TREE).with_file_name("");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(beside)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(".replaced-")
        {
            found.push(entry.path());
        }
    }
    Ok(found)
}

fn read(server: &Server, name: &str) -> Option<String> {
    std::fs::read_to_string(Path::new(&server.root).join(TREE).join(name)).ok()
}

async fn until(is_so: impl Fn() -> bool) {
    while !is_so() {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn an_undo_finds_what_is_missing() -> Result<()> {
    let server = server().await?;
    let restores = &server.restores;
    let mut thread = thread(&server)?;
    for restores_files in [true, false] {
        let missing = restores.missing_for_undo(&thread, restores_files).await;
        assert_eq!(missing, Some(MissingWorktree::Gone));
    }
    leave_files(&server)?;
    let missing = restores.missing_for_undo(&thread, true).await;
    assert_eq!(missing, Some(MissingWorktree::Leftover));
    // Only putting files back needs the checkout.
    assert_eq!(restores.missing_for_undo(&thread, false).await, None);

    // Not one that this server would not have made.
    let mine = format!("{}/mine/repo/one", server.root);
    let other = thread_at("project", Some("one"), &mine)?;
    assert_eq!(restores.missing_for_undo(&other, true).await, None);
    thread.branch = None;
    assert_eq!(restores.missing_for_undo(&thread, true).await, None);
    Ok(())
}

#[tokio::test]
async fn a_worktree_that_is_gone_is_checked_out_again() -> Result<()> {
    let server = server().await?;
    assert!(made(&server, MissingWorktree::Gone).await?.is_none());
    server.sh(&format!("[ $(git -C {TREE} branch --show-current) = one ]"))?;
    assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
    let thread = thread(&server)?;
    let missing = server.restores.missing_for_undo(&thread, true).await;
    assert_eq!(missing, None);
    Ok(())
}

#[tokio::test]
async fn what_a_removal_left_is_merged_and_kept_until_the_files_are_back() -> Result<()> {
    for undone in [true, false] {
        let server = server().await?;
        leave_files(&server)?;
        let mut replaced = made(&server, MissingWorktree::Leftover)
            .await?
            .ok_or_else(|| anyhow!("nothing was set aside"))?;
        assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
        assert_eq!(read(&server, ".env"), None);

        replaced.merge().await;
        assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
        assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
        assert_eq!(read(&server, "sub/new").as_deref(), Some("new\n"));
        if undone {
            replaced.discard().await;
            assert!(aside(&server)?.is_empty());
        } else {
            // Nobody else has these contents.
            drop(replaced);
            let left = aside(&server)?;
            assert_eq!(left.len(), 1);
            let changed = std::fs::read_to_string(left[0].join("folder/a.txt"))?;
            assert_eq!(changed, "changed\n");
        }
    }
    Ok(())
}

#[tokio::test]
async fn it_goes_back_when_the_undo_ends_before_it_is_merged() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
    drop(replaced);
    assert_eq!(named(&server, UNDO, false).await?, [""; 0]);
    assert!(aside(&server)?.is_empty());

    // Also when git cannot make the worktree.
    server.sh("cd repo; git worktree prune; git branch -q -D one")?;
    assert!(made(&server, MissingWorktree::Leftover).await.is_err());
    until(|| aside(&server).is_ok_and(|left| left.is_empty())).await;
    assert_eq!(read(&server, "a.txt").as_deref(), Some("changed\n"));
    assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
    assert_eq!(read(&server, ".git"), None);
    Ok(())
}

/// Set aside, then killed: nothing of the process ends its work. The effect is
/// repeated by the next server.
fn killed(replaced: Option<Box<dyn ReplacedFolder>>) -> Result<()> {
    std::mem::forget(replaced.ok_or_else(|| anyhow!("nothing was set aside"))?);
    Ok(())
}

#[tokio::test]
async fn a_folder_set_aside_when_the_server_was_killed_is_found_again() -> Result<()> {
    // Before git made the worktree again, or after it.
    for made_already in [false, true] {
        let server = server().await?;
        leave_files(&server)?;
        killed(made(&server, MissingWorktree::Leftover).await?)?;
        if !made_already {
            server.sh(&format!("rm -rf {TREE}"))?;
        }

        let thread = thread(&server)?;
        let missing = server.restores.missing_for_undo(&thread, true).await;
        let expected = if made_already {
            MissingWorktree::SetAside
        } else {
            MissingWorktree::Gone
        };
        assert_eq!(missing, Some(expected));
        let again = made(&server, expected).await?;
        let mut again = again.ok_or_else(|| anyhow!("it was not found"))?;
        again.merge().await;
        assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
        assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
        again.discard().await;
        assert!(aside(&server)?.is_empty());
        assert_eq!(server.restores.missing_for_undo(&thread, true).await, None);
    }
    Ok(())
}

/// The first undo came as far as the files, and deleted one that the checkout had.
#[tokio::test]
async fn what_was_merged_before_a_kill_is_dropped_and_not_merged_again() -> Result<()> {
    for is_gone in [false, true] {
        let server = server().await?;
        leave_files(&server)?;
        let mut first = made(&server, MissingWorktree::Leftover)
            .await?
            .ok_or_else(|| anyhow!("nothing was set aside"))?;
        first.merge().await;
        std::mem::forget(first);
        server.sh(&if is_gone {
            format!("rm -rf {TREE}")
        } else {
            format!("rm {TREE}/a.txt")
        })?;

        let thread = thread(&server)?;
        let missing = server.restores.missing_for_undo(&thread, true).await;
        let missing = missing.ok_or_else(|| anyhow!("it was not found"))?;
        let again = made(&server, missing).await?;
        let mut again = again.ok_or_else(|| anyhow!("it was not taken up"))?;
        again.merge().await;
        // A worktree made anew has it from its branch.
        let expected = is_gone.then_some("one\n");
        assert_eq!(read(&server, "a.txt").as_deref(), expected);
        again.discard().await;
        assert!(aside(&server)?.is_empty());
    }
    Ok(())
}

/// The checkout that is there may have been worked in, so only what was set
/// aside waits for the next undo.
#[tokio::test]
async fn a_failed_retry_leaves_the_worktree_and_what_was_set_aside() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    killed(made(&server, MissingWorktree::Leftover).await?)?;
    server.sh(&format!("echo later > {TREE}/later"))?;
    let other = attempt("command:other", false);
    let again = made_by(&server, MissingWorktree::SetAside, other).await?;
    assert!(again.is_some());
    drop(again);
    assert_eq!(read(&server, "later").as_deref(), Some("later\n"));
    assert_eq!(aside(&server)?.len(), 1);

    // Another worktree's, whose name only starts the same.
    let other = thread_at(
        "project",
        Some("two"),
        &format!("{}/{TREE}-two", server.root),
    )?;
    server.sh(&format!("git -C repo worktree add -q -b two ../{TREE}-two"))?;
    assert_eq!(server.restores.missing_for_undo(&other, true).await, None);
    // And the other way round.
    server.sh(&format!(
        "cd {TREE}/..; rm -r .replaced-*; mkdir -p .replaced-one-two-abcd1234/folder; \
         echo -n {} > .replaced-one-two-abcd1234/thread",
        thread(&server)?.id
    ))?;
    let thread = thread(&server)?;
    assert_eq!(server.restores.missing_for_undo(&thread, true).await, None);
    Ok(())
}

/// A folder that an earlier undo of `thread` set aside.
fn leave_aside(server: &Server, random: &str, thread: &str, script: &str) -> Result<()> {
    let beside = TREE.trim_end_matches("/one");
    server.sh(&format!(
        "mkdir -p {beside}/.replaced-one-{random}/folder; cd {beside}/.replaced-one-{random}; \
         echo -n {thread} > thread; cd folder; {script}"
    ))
}

#[tokio::test]
async fn all_that_earlier_undos_set_aside_is_taken_up_the_newest_first() -> Result<()> {
    for missing in [
        MissingWorktree::Leftover,
        MissingWorktree::Gone,
        MissingWorktree::SetAside,
    ] {
        let server = server().await?;
        let id = thread(&server)?.id;
        let old =
            "echo oldest > .env; echo 1 > oldest; echo oldest > a.txt; touch -d 1970-01-01T00:16:40Z ../thread";
        leave_aside(&server, "aaaa", id.as_str(), old)?;
        let old = "echo older > .env; echo 2 > older; touch -d 1970-01-01T00:33:20Z ../thread";
        leave_aside(&server, "zzzz", id.as_str(), old)?;
        match missing {
            MissingWorktree::Leftover => leave_files(&server)?,
            MissingWorktree::Gone | MissingWorktree::OfTask { .. } => {}
            MissingWorktree::SetAside => {
                server.sh(&format!("git -C repo worktree add -q ../{TREE} one"))?;
            }
        }
        assert_eq!(found(&server).await?, Some(missing));
        let replaced = made(&server, missing).await?;
        let mut replaced = replaced.ok_or_else(|| anyhow!("{missing:?}: nothing found"))?;
        replaced.merge().await;
        let newest = match missing {
            MissingWorktree::Leftover => "key\n",
            _ => "older\n",
        };
        assert_eq!(read(&server, ".env").as_deref(), Some(newest));
        assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
        assert_eq!(read(&server, "older").as_deref(), Some("2\n"));
        assert_eq!(read(&server, "oldest").as_deref(), Some("1\n"));
        replaced.discard().await;
        // The other versions of `.env` are only there.
        let left = aside(&server)?;
        assert!(!left.is_empty());
        for left in left {
            assert!(left.join("kept/.env").exists(), "{missing:?}");
            assert!(left.join("thread").exists());
        }
        // It is not taken up again.
        assert_eq!(found(&server).await?, None);
    }
    Ok(())
}

/// The folder of another thread that had a worktree of this name.
#[tokio::test]
async fn what_was_set_aside_for_another_thread_stays_there() -> Result<()> {
    let server = server().await?;
    leave_aside(&server, "aaaa", "thread:other", "echo theirs > .env")?;
    leave_files(&server)?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
    replaced.merge().await;
    replaced.discard().await;
    assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
    let left = aside(&server)?;
    assert_eq!(left.len(), 1);
    let theirs = std::fs::read_to_string(left[0].join("folder/.env"))?;
    assert_eq!(theirs, "theirs\n");
    assert_eq!(found(&server).await?, None);
    Ok(())
}

#[tokio::test]
async fn a_folder_that_cannot_be_moved_does_not_keep_the_rest_from_it() -> Result<()> {
    let server = server().await?;
    let id = thread(&server)?.id;
    leave_aside(&server, "aaaa", id.as_str(), "echo 1 > older")?;
    leave_files(&server)?;
    // Many of both, as the order in which a folder is read is not known.
    server.sh(&format!(
        "cd repo; git checkout -q one
         for n in 1 2 3 4 5 6 7 8; do
           mkdir sub$n ../{TREE}/sub$n; echo x > sub$n/x
           echo new > ../{TREE}/sub$n/new; echo mine > ../{TREE}/mine$n; chmod 500 ../{TREE}/sub$n
         done
         git add -A; git commit -qm sub; git checkout -q -"
    ))?;
    let arrived = |name: &str, contents: &str| {
        (1..=8)
            .all(|n| read(&server, &name.replace('N', &n.to_string())).as_deref() == Some(contents))
    };
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
    replaced.merge().await;
    assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
    assert!(arrived("mineN", "mine\n"));
    assert_eq!(read(&server, "older").as_deref(), Some("1\n"));
    assert_eq!(read(&server, "sub1/new"), None);
    // What did not arrive is not deleted, and the next undo tries it again.
    replaced.discard().await;
    server.sh(&format!("chmod 700 {TREE}/../.replaced-one-*/folder/sub*"))?;
    assert_eq!(found(&server).await?, Some(MissingWorktree::SetAside));
    let replaced = made(&server, MissingWorktree::SetAside).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("it was not taken up"))?;
    replaced.merge().await;
    assert!(arrived("subN/new", "new\n"));
    replaced.discard().await;
    assert!(aside(&server)?.is_empty());
    Ok(())
}

/// The first undo went on although a part could not be moved, and then deleted files.
/// Only what had not arrived comes with the next one.
#[tokio::test]
async fn the_rest_of_a_merge_does_not_bring_back_what_an_undo_deleted() -> Result<()> {
    let hook = "repo/.git/hooks/post-checkout";
    for (mode, is_gone) in [("500", false), ("000", false), ("500", true)] {
        let server = server().await?;
        server.sh(&format!(
            "cd repo; git checkout -q one; mkdir -p sub/deep; echo x > sub/x; echo x > sub/deep/x
             git add -A; git commit -qm sub; git checkout -q -; cd ..
             mkdir -p repo/.git/hooks; printf '#!/bin/sh\\necho hook > made\\n' > {hook}; chmod +x {hook}"
        ))?;
        leave_files(&server)?;
        server.sh(&format!(
            "cd {TREE}; echo old > made; mkdir sub/deep; echo old > sub/x; echo old > sub/deep/x
             echo new > sub/deep/new; chmod {mode} sub/deep; chmod 500 sub"
        ))?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
        replaced.merge().await;
        assert_eq!(read(&server, "sub/new"), None);
        // The files go back to a checkpoint that has none of these.
        server.sh(&format!("cd {TREE}; rm -r a.txt made sub"))?;
        replaced.discard().await;

        server.sh(&format!(
            "cd {TREE}/../.replaced-one-*/folder; chmod 700 sub; chmod 700 sub/deep"
        ))?;
        if is_gone {
            server.sh(&format!("rm -r {TREE} {hook}"))?;
        }
        let missing = found(&server).await?;
        let missing = missing.ok_or_else(|| anyhow!("{mode}: it was not found"))?;
        let again = made(&server, missing).await?;
        let mut again = again.ok_or_else(|| anyhow!("{mode}: it was not taken up"))?;
        again.merge().await;
        // A worktree made anew has these from its branch.
        let of_branch = |contents| is_gone.then_some(contents);
        assert_eq!(read(&server, "a.txt").as_deref(), of_branch("one\n"));
        assert_eq!(read(&server, "sub/x").as_deref(), of_branch("x\n"));
        assert_eq!(read(&server, "sub/deep/x").as_deref(), of_branch("x\n"));
        assert_eq!(read(&server, "made"), None, "{mode} {is_gone}");
        assert_eq!(read(&server, "sub/new").as_deref(), Some("new\n"));
        assert_eq!(read(&server, "sub/deep/new").as_deref(), Some("new\n"));
        again.discard().await;
        assert!(aside(&server)?.is_empty(), "{mode} {is_gone}");
    }
    Ok(())
}

/// Without the list of what must not come back nothing is moved, now or later.
#[tokio::test]
async fn a_folder_of_which_nothing_can_be_noted_is_kept_as_it_is() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
    server.sh(&format!(
        "mkdir {TREE}/../$(ls -A {TREE}/.. | grep replaced)/superseded.new"
    ))?;
    replaced.merge().await;
    replaced.discard().await;
    assert_eq!(read(&server, ".env"), None);
    let left = aside(&server)?;
    assert_eq!(left.len(), 1);
    for (name, contents) in [
        ("a.txt", "changed\n"),
        (".env", "key\n"),
        ("sub/new", "new\n"),
    ] {
        let kept = std::fs::read_to_string(left[0].join("kept").join(name))?;
        assert_eq!(kept, contents);
    }
    assert_eq!(found(&server).await?, None);
    Ok(())
}

/// The server ends while a folder goes back: after the new checkout was moved
/// away, or after the folder is in its place.
#[tokio::test]
async fn a_folder_that_was_going_back_when_the_server_ended_is_whole() -> Result<()> {
    for is_back in [false, true] {
        let server = server().await?;
        leave_files(&server)?;
        killed(made(&server, MissingWorktree::Leftover).await?)?;
        server.sh(&format!(
            "cd {TREE}/..; mv one $(echo .replaced-one-*)/checkout; {}",
            if is_back {
                "mv .replaced-one-*/folder one"
            } else {
                ""
            }
        ))?;
        let thread = thread(&server)?;
        let missing = server.restores.missing_for_undo(&thread, true).await;
        let expected = if is_back {
            MissingWorktree::Leftover
        } else {
            MissingWorktree::Gone
        };
        assert_eq!(missing, Some(expected));
        let replaced = made(&server, expected).await?;
        let mut replaced = replaced.ok_or_else(|| anyhow!("nothing to take up"))?;
        replaced.merge().await;
        assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
        assert_eq!(read(&server, "sub/new").as_deref(), Some("new\n"));
        replaced.discard().await;
        assert!(aside(&server)?.is_empty());
    }
    Ok(())
}

/// It is not put in the place of the good checkout.
#[tokio::test]
async fn an_undo_that_fails_leaves_what_an_earlier_one_set_aside() -> Result<()> {
    let server = server().await?;
    let id = thread(&server)?.id;
    leave_aside(&server, "aaaa", id.as_str(), "echo old > .env")?;
    let (thread, lease) = (thread(&server)?, Arc::new(FolderLease::new(())));
    let making = { &server.restores }.make_again_for_undo(
        &thread,
        MissingWorktree::Gone,
        Some(lease.clone()),
        only_attempt(),
    );
    let replaced = making.await.map_err(|error| anyhow!("{error}"))?;
    drop(replaced.ok_or_else(|| anyhow!("it was not taken up"))?);
    // What still moves folders has the lease.
    until(|| Arc::strong_count(&lease) == 1).await;
    assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
    let left = aside(&server)?;
    assert_eq!(left.len(), 1);
    assert!(left[0].join("folder/.env").exists());
    Ok(())
}

/// Somebody worked in the new checkout before the undo failed.
#[tokio::test]
async fn a_checkout_with_work_in_it_gives_way_but_stays() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    server.sh(&format!("echo work > {TREE}/a.txt"))?;
    drop(replaced);
    // Who asks where it is gets the answer for when all has moved.
    let kept = named(&server, UNDO, false).await?;
    assert_eq!(read(&server, "a.txt").as_deref(), Some("changed\n"));
    let left = aside(&server)?;
    assert_eq!(left.len(), 1);
    assert_eq!(kept, [left[0].to_string_lossy()]);
    let work = std::fs::read_to_string(left[0].join("changed/a.txt"))?;
    assert_eq!(work, "work\n");
    Ok(())
}

/// Git says nothing of these unless it is asked, and the person's settings can keep
/// it from saying more.
#[tokio::test]
async fn a_checkout_with_files_that_a_hook_made_gives_way_but_stays() -> Result<()> {
    for (file, setting) in [
        (".env", "true"),
        (".env", "git config status.showUntrackedFiles no"),
        ("node_modules/x", "true"),
        ("made", "git config status.showUntrackedFiles no"),
    ] {
        let server = server().await?;
        server.sh(&format!(
            "cd repo; {setting}; echo node_modules >> .git/info/exclude; mkdir -p .git/hooks
             printf '#!/bin/sh\\nmkdir -p node_modules; echo hook > {file}\\n' > .git/hooks/post-checkout
             chmod +x .git/hooks/post-checkout"
        ))?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        assert_eq!(read(&server, file).as_deref(), Some("hook\n"));
        drop(replaced);
        until(|| read(&server, "a.txt").as_deref() == Some("changed\n")).await;
        assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
        let left = aside(&server)?;
        assert_eq!(left.len(), 1, "{file}");
        let made = std::fs::read_to_string(left[0].join("changed").join(file))?;
        assert_eq!(made, "hook\n");
    }
    Ok(())
}

/// One that git filled is no reason to keep the checkout, one with files of its own is.
#[tokio::test]
async fn a_checkout_gives_way_with_its_submodules_unless_they_have_files() -> Result<()> {
    for has_files in [false, true] {
        let server = server().await?;
        server.sh(
            "git config --global protocol.file.allow always; git init -q sub; cd sub
             echo '*.log' > .gitignore; git add -A; git commit -qm sub
             cd ../repo; git checkout -q one; git submodule --quiet add ../sub sub 2> /dev/null
             git commit -qm sub; git checkout -q -",
        )?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        assert_eq!(read(&server, "sub/.gitignore").as_deref(), Some("*.log\n"));
        if has_files {
            server.sh(&format!("echo mine > {TREE}/sub/a.log"))?;
        }
        drop(replaced);
        until(|| read(&server, "a.txt").as_deref() == Some("changed\n")).await;
        if has_files {
            let left = aside(&server)?;
            assert!(left[0].join("changed/sub/a.log").exists());
        } else {
            until(|| aside(&server).is_ok_and(|left| left.is_empty())).await;
        }
    }
    Ok(())
}

/// The default that a hook of the repository writes wins, but the person's own
/// is not deleted. Another version of a file that git knows is.
#[tokio::test]
async fn an_ignored_file_that_a_hook_wrote_anew_is_kept_as_it_was() -> Result<()> {
    for (default, is_kept) in [("default", true), ("key", false)] {
        let server = server().await?;
        server.sh(&format!(
            "cd repo/.git; mkdir -p hooks; printf '#!/bin/sh\\necho {default} > .env\\n' > hooks/post-checkout; \
             chmod +x hooks/post-checkout"
        ))?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
        replaced.merge().await;
        let expected = format!("{default}\n");
        assert_eq!(read(&server, ".env"), Some(expected));
        replaced.discard().await;
        let left = aside(&server)?;
        assert_eq!(left.len(), usize::from(is_kept));
        for left in left {
            let kept = std::fs::read_to_string(left.join("kept/.env"))?;
            assert_eq!(kept, "key\n");
        }
    }
    Ok(())
}

#[tokio::test]
async fn nothing_moves_when_the_branch_is_gone() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    server.sh("cd repo; git worktree add -q ../elsewhere -b two; rm -r ../elsewhere; git branch -D -q one")?;
    assert!(made(&server, MissingWorktree::Leftover).await.is_err());
    assert!(aside(&server)?.is_empty());
    assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
    // Nor is another worktree forgotten, whose folder may only be out of reach.
    server.sh("ls repo/.git/worktrees/elsewhere/HEAD")?;
    Ok(())
}

/// One that was set aside by an undo which is over, with its message.
async fn told(server: &Server) -> Result<PathBuf> {
    let mut replaced = made(server, MissingWorktree::Leftover)
        .await?
        .ok_or_else(|| anyhow!("nothing was set aside"))?;
    replaced.merge().await;
    drop(replaced);
    let left = aside(server)?;
    assert_eq!(left.len(), 1);
    Ok(left[0].clone())
}

/// The next undo that works would delete it otherwise, with the only copy of an edit.
#[tokio::test]
async fn what_a_message_named_is_never_deleted() -> Result<()> {
    // The server is killed before `told` is there, after it, or not at all.
    for (is_told, request) in [
        (false, "command:next"),
        (true, UNDO),
        (true, "command:next"),
    ] {
        let server = server().await?;
        leave_files(&server)?;
        let folder = told(&server).await?;
        let name = folder.to_string_lossy().into_owned();
        if is_told {
            assert_eq!(named(&server, UNDO, false).await?, [name.as_str()]);
            assert_eq!(std::fs::read_to_string(folder.join("told"))?, UNDO);
        }
        let next = made_by(&server, MissingWorktree::SetAside, attempt(request, false)).await?;
        let mut next = next.ok_or_else(|| anyhow!("it was not taken up"))?;
        next.merge().await;
        next.discard().await;
        assert_eq!(found(&server).await?, None);
        if !is_told {
            assert!(aside(&server)?.is_empty());
            continue;
        }
        let kept = std::fs::read_to_string(folder.join("kept/a.txt"))?;
        assert_eq!(kept, "changed\n");
        // Not again at each undo that works; one that fails names all there is.
        let mut expected = vec![name.as_str()];
        assert_eq!(named(&server, "command:later", false).await?, expected);
        expected.retain(|_| request == UNDO);
        assert_eq!(named(&server, request, true).await?, expected);
    }
    Ok(())
}

#[tokio::test]
async fn what_cannot_be_marked_as_named_is_not_named() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    let folder = told(&server).await?.display().to_string();
    server.sh(&format!("chmod 500 {folder}"))?;
    let named = named(&server, UNDO, false).await?;
    server.sh(&format!("chmod 700 {folder}"))?;
    assert_eq!(named, [""; 0]);
    Ok(())
}

/// Nobody misses folders without a file.
#[tokio::test]
async fn a_named_folder_of_which_all_arrived_is_not_kept() -> Result<()> {
    let server = server().await?;
    let id = thread(&server)?.id;
    leave_aside(
        &server,
        "aaaa",
        id.as_str(),
        "mkdir -p sub/deep; echo 1 > sub/deep/x",
    )?;
    server.sh(&format!("git -C repo worktree add -q ../{TREE} one"))?;
    server.sh(&format!("mkdir -p {TREE}/sub/deep"))?;
    // It fails once all has moved.
    let replaced = made(&server, MissingWorktree::SetAside).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("it was not taken up"))?;
    replaced.merge().await;
    drop(replaced);
    assert_eq!(named(&server, UNDO, false).await?.len(), 1);
    let replaced = made(&server, MissingWorktree::SetAside).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("it was not taken up"))?;
    replaced.merge().await;
    replaced.discard().await;
    assert_eq!(read(&server, "sub/deep/x").as_deref(), Some("1\n"));
    assert!(aside(&server)?.is_empty());
    Ok(())
}

/// Git gives the worktree made next what it knew of this one, so a commit would land
/// there.
#[tokio::test]
async fn a_checkout_that_gave_way_is_none_for_git() -> Result<()> {
    // Or the server is killed right after the checkout was moved.
    for is_killed in [false, true] {
        let server = server().await?;
        server.sh(SUBMODULE)?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        // A repository of its own stays one.
        server.sh(&format!(
            "cd {TREE}; echo work > a.txt; echo work > sub/x; git init -q mine"
        ))?;
        if is_killed {
            killed(replaced)?;
            server.sh(&format!(
                "cd {TREE}/..; mv one $(echo .replaced-one-*)/changed"
            ))?;
        } else {
            drop(replaced);
            let named = named(&server, UNDO, false).await?;
            // Not only once another undo comes.
            assert!(Path::new(&named[0]).join("changed/.git-was").is_file());
            server.sh(&format!("rm -r {TREE}"))?;
        }
        let again = made(&server, MissingWorktree::Gone).await?;
        let changed = aside(&server)?[0].join("changed");
        server.sh(&format!(
            "one=$(git -C repo rev-parse one)
             for folder in . sub; do
               cd {}/$folder; [ ! -e .git ]; [ -f .git-was ]
               if git commit -qam lands 2> /dev/null; then exit 1; fi
             done
             [ -d ../mine/.git ]
             [ $(git -C {}/repo rev-parse one) = $one ]",
            changed.display(),
            server.root
        ))?;
        assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
        drop(again);
    }
    Ok(())
}

/// A hook that installs gigabytes would do it for each attempt, and all would stay.
#[tokio::test]
async fn all_attempts_of_an_undo_leave_one_checkout() -> Result<()> {
    for exit in [0, 1] {
        let server = server().await?;
        server.sh(&format!(
            "cd repo; echo node_modules >> .git/info/exclude; mkdir -p .git/hooks
             printf '#!/bin/sh\\nmkdir node_modules; echo x > node_modules/x; echo >> {}/ran; exit {exit}\\n' > .git/hooks/post-checkout
             chmod +x .git/hooks/post-checkout",
            server.root
        ))?;
        leave_files(&server)?;
        for nth in 1..=4 {
            let missing = found(&server).await?;
            let missing = missing.ok_or_else(|| anyhow!("{nth}: nothing is missing"))?;
            let replaced = made_by(&server, missing, attempt(UNDO, nth < 4)).await;
            assert_eq!(replaced.is_ok(), exit == 0, "{nth}");
            drop(replaced);
            // For when it has gone back, without the mark that a message leaves.
            assert_eq!(named(&server, UNDO, false).await?.len(), 1);
            let left = aside(&server)?;
            assert_eq!(left.len(), 1, "{nth}");
            assert_eq!(left[0].join("changed/node_modules/x").exists(), nth == 4);
            assert_eq!(left[0].join("folder/.env").exists(), nth < 4);
            if nth < 4 {
                std::fs::remove_file(left[0].join("told"))?;
            }
        }
        assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
        server.sh("[ $(wc -l < ran) = 1 ]")?;
    }
    Ok(())
}

/// The next attempt has the checkout of the one before, and what came to it since.
#[tokio::test]
async fn a_later_attempt_goes_on_with_the_checkout_and_merges() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    let first = made_by(&server, MissingWorktree::Leftover, attempt(UNDO, true)).await?;
    server.sh(&format!("echo work > {TREE}/work"))?;
    drop(first);
    until(|| read(&server, "work").is_some()).await;
    // A clean one goes, and the folder goes back at once.
    let second = made_by(&server, MissingWorktree::SetAside, attempt(UNDO, true)).await?;
    let mut second = second.ok_or_else(|| anyhow!("it was not taken up"))?;
    second.merge().await;
    second.discard().await;
    assert_eq!(read(&server, "work").as_deref(), Some("work\n"));
    assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
    assert!(aside(&server)?.is_empty());
    Ok(())
}

/// Status is silent about both.
#[tokio::test]
async fn a_checkout_with_work_that_status_hides_gives_way_but_stays() -> Result<()> {
    for work in [
        "git update-index --assume-unchanged a.txt; echo work > a.txt",
        "git checkout -q --detach; echo work > a.txt; git commit -qam work",
    ] {
        let server = server().await?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        server.sh(&format!(
            "cd {TREE}; {work}; [ -z \"$(git status --porcelain)\" ]"
        ))?;
        drop(replaced);
        let named = named(&server, UNDO, false).await?;
        assert_eq!(named.len(), 1, "{work}");
        let kept = std::fs::read_to_string(Path::new(&named[0]).join("changed/a.txt"))?;
        assert_eq!(kept, "work\n");
    }
    Ok(())
}

/// A hook of the repository that runs `script` in each new checkout.
fn hook(server: &Server, script: &str) -> Result<()> {
    server.sh(&format!(
        "mkdir -p repo/.git/hooks; cat > repo/.git/hooks/post-checkout << 'END'
#!/bin/sh
{script}
END
chmod +x repo/.git/hooks/post-checkout"
    ))
}

#[tokio::test]
async fn a_folder_that_cannot_be_read_does_not_keep_the_rest_from_it() -> Result<()> {
    for theirs in ["755", "000"] {
        let server = server().await?;
        hook(&server, "mkdir sub; echo x > sub/x; chmod 000 sub")?;
        leave_files(&server)?;
        server.sh(&format!(
            "echo mine > {TREE}/mine; chmod {theirs} {TREE}/sub"
        ))?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
        replaced.merge().await;
        assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
        assert_eq!(read(&server, "mine").as_deref(), Some("mine\n"));
        // The files that go back can take the folder away.
        server.sh(&format!("chmod 700 {TREE}/sub; rm -r {TREE}/sub"))?;
        replaced.discard().await;
        let left = aside(&server)?;
        assert_eq!(left.len(), 1);
        server.sh(&format!("chmod 700 {}/kept/sub", left[0].display()))?;
        let new = std::fs::read_to_string(left[0].join("kept/sub/new"))?;
        assert_eq!(new, "new\n");
        assert_eq!(found(&server).await?, None);
    }
    Ok(())
}

/// Its files moved one by one into another repository make neither of the two.
#[tokio::test]
async fn a_repository_that_the_checkout_has_too_is_kept_whole() -> Result<()> {
    let server = server().await?;
    let vendor = "git init -q vendor; cd vendor; git commit -q --allow-empty -m";
    hook(
        &server,
        &format!("unset GIT_DIR GIT_WORK_TREE; {vendor} theirs"),
    )?;
    leave_files(&server)?;
    server.sh(&format!(
        "cd {TREE}; {vendor} mine; git branch unpushed; echo new > new"
    ))?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
    replaced.merge().await;
    replaced.discard().await;
    assert_eq!(read(&server, ".env").as_deref(), Some("key\n"));
    let left = aside(&server)?;
    assert_eq!(left.len(), 1);
    server.sh(&format!(
        "[ $(git -C {TREE}/vendor log --all --format=%s) = theirs ]; [ ! -e {TREE}/vendor/new ]
         cd {}/kept/vendor; [ $(git log -1 --format=%s unpushed) = mine ]; [ -f new ]",
        left[0].display()
    ))?;
    Ok(())
}

/// The person makes readable what could not be moved, and undoes again: in the worktree
/// the undo would delete it.
#[tokio::test]
async fn what_a_message_named_is_not_moved_into_the_worktree() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    server.sh(&format!(
        "cd {TREE}; mkdir data; echo 1 > data/x; chmod 500 data"
    ))?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
    replaced.merge().await;
    replaced.discard().await;
    let folder = named(&server, UNDO, true).await?;
    assert_eq!(folder.len(), 1);
    server.sh(&format!("chmod 700 {}/folder/data", folder[0]))?;
    let next = attempt("command:next", false);
    let next = made_by(&server, MissingWorktree::SetAside, next).await?;
    let mut next = next.ok_or_else(|| anyhow!("it was not taken up"))?;
    next.merge().await;
    assert_eq!(read(&server, "data/x"), None);
    server.sh(&format!("git -C {TREE} clean -fdq"))?;
    next.discard().await;
    let data = std::fs::read_to_string(Path::new(&folder[0]).join("kept/data/x"))?;
    assert_eq!(data, "1\n");
    assert_eq!(found(&server).await?, None);
    Ok(())
}

/// A server that still runs in the folder writes where it is now.
#[tokio::test]
async fn what_is_written_after_the_merge_is_kept() -> Result<()> {
    for (written, is_kept) in [
        ("true", false),
        ("echo log > new", true),
        ("echo log > sub/log", true),
        // The checkout has it too.
        ("echo since > a.txt", true),
    ] {
        let server = server().await?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        let mut replaced = replaced.ok_or_else(|| anyhow!("nothing was set aside"))?;
        replaced.merge().await;
        let folder = aside(&server)?[0].clone();
        server.sh(&format!(
            "cd {}/folder; mkdir -p sub; {written}",
            folder.display()
        ))?;
        replaced.discard().await;
        assert_eq!(folder.join("kept").exists(), is_kept, "{written}");
        assert_eq!(folder.exists(), is_kept, "{written}");
    }
    Ok(())
}

const SUBMODULE: &str = "git config --global protocol.file.allow always; git init -q sub; cd sub
    echo sub > x; git add -A; git commit -qm sub
    cd ../repo; git checkout -q one; git submodule --quiet add ../sub sub 2> /dev/null
    git commit -qm sub; git checkout -q -";

/// Commits that no branch of the repository has, in the worktree and its submodule.
const WORK: &str = "git checkout -q --detach; echo work > a.txt; git commit -qam work
    cd sub; git checkout -q -b mine; echo work > x; git commit -qam mine
    echo stash > x; git stash -q; cd ..";

/// All of [`WORK`] is in the only folder that is set aside, or named for it.
fn is_saved(server: &Server) -> Result<()> {
    let folder = aside(server)?[0].clone();
    let name = folder.to_string_lossy();
    let random = name.rsplit('-').next().unwrap_or_default();
    server.sh(&format!(
        "[ $(git -C repo log -1 --format=%s refs/talia/undo/{random}) = work ]
         cd {name}; [ -f changed/.git-was ]
         its='git --git-dir=modules/sub --work-tree=changed/sub'
         [ $($its log -1 --format=%s mine) = mine ]; [ $($its stash list | wc -l) = 1 ]"
    ))
}

/// Git forgets them with the worktree, at the next prune.
#[tokio::test]
async fn commits_in_a_checkout_that_gave_way_are_not_lost() -> Result<()> {
    // By this server, by the next undo after a kill, or by the start of a turn.
    // Newer versions of git can write a relative path into `.git`.
    for way in ["drop", "relative", "undo", "turn"] {
        let server = server().await?;
        server.sh(SUBMODULE)?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        server.sh(&format!("cd {TREE}; {WORK}"))?;
        if way == "relative" {
            let to = "../../../../repo/.git/worktrees/one";
            server.sh(&format!(
                "cd {TREE}; echo 'gitdir: {to}' > .git; git status > /dev/null"
            ))?;
        }
        if ["drop", "relative"].contains(&way) {
            drop(replaced);
            assert_eq!(named(&server, UNDO, false).await?.len(), 1);
            server.sh(&format!("rm -r {TREE}"))?;
        } else {
            killed(replaced)?;
            server.sh(&format!(
                "cd {TREE}/..; mv one $(echo .replaced-one-*)/changed"
            ))?;
        }
        let mut again = None;
        if way == "turn" {
            let thread = thread(&server)?;
            let restored = server.restores.restore(&thread).await;
            restored.map_err(|error| anyhow!("{error}"))?;
        } else {
            again = made(&server, MissingWorktree::Gone).await?;
        }
        is_saved(&server)?;
        // The worktree made since has its own.
        assert_eq!(read(&server, "sub/x").as_deref(), Some("sub\n"), "{way}");
        server.sh(&format!("git -C {TREE}/sub status --porcelain"))?;
        drop(again);
    }
    Ok(())
}

/// Until then another thread of the repository can need its worktree, and git prunes.
#[tokio::test]
async fn nothing_makes_git_forget_a_checkout_that_is_not_saved_yet() -> Result<()> {
    let server = server().await?;
    server.sh(SUBMODULE)?;
    leave_files(&server)?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    // The ref for the commit cannot be made beside this one.
    server.sh(&format!(
        "git -C repo update-ref refs/talia/undo one; git -C repo branch two
         cd {TREE}; {WORK}"
    ))?;
    drop(replaced);
    assert_eq!(named(&server, UNDO, false).await?.len(), 1);
    server.sh(&format!("rm -r {TREE}"))?;

    let two = format!("{}/{TREE}", server.root).replace("repo/one", "repo/two");
    let two = thread_at("project", Some("two"), &two)?;
    let restored = server.restores.restore(&two).await;
    restored.map_err(|error| anyhow!("{error}"))?;
    server.sh("git -C repo worktree prune")?;

    // Nor does a turn go on without it, also of another thread in the same worktree.
    let mut other = thread(&server)?;
    other.id = ThreadId::new("other")?;
    let failure = async || {
        let restored = server.restores.restore(&other).await;
        restored.map_or_else(|error| error.to_string(), |()| String::new())
    };
    let failed = failure().await;
    assert!(failed.contains("could not be saved: "), "{failed}");
    assert!(failed.contains("'refs/talia/undo' exists"), "{failed}");
    // As when its disk is away.
    server.sh("mv repo away")?;
    assert_ne!(failure().await, "");
    server.sh("mv away repo; git -C repo update-ref -d refs/talia/undo")?;
    assert_eq!(failure().await, "");
    is_saved(&server)?;
    server.sh("[ ! -e repo/.git/worktrees/one/locked ]")?;
    Ok(())
}

/// One that a kill left right before the checkout moved, or that did not help because
/// it could not move, is no lock for good. One that a person made is.
#[tokio::test]
async fn a_lock_goes_unless_a_person_made_it() -> Result<()> {
    let record = "repo/.git/worktrees/one";
    for way in ["killed", "killed, then gone", "failed", "person"] {
        let server = server().await?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        let folder = aside(&server)?[0].clone();
        let folder = folder.display();
        if way.starts_with("killed") {
            killed(replaced)?;
            server.sh(&format!(
                "ln -s $PWD/{record} {folder}/record
                 printf 'an undo of talia moves this checkout' > {record}/locked"
            ))?;
            let mut missing = MissingWorktree::SetAside;
            if way != "killed" {
                server.sh(&format!("rm -r {TREE}"))?;
                missing = MissingWorktree::Gone;
            }
            let again = made(&server, missing).await?;
            let mut again = again.ok_or_else(|| anyhow!("it was not found"))?;
            again.merge().await;
            again.discard().await;
            assert!(aside(&server)?.is_empty(), "{way}");
        } else if way == "failed" {
            // A folder that nobody may write to cannot get another parent.
            server.sh(&format!("chmod 555 {TREE}"))?;
            drop(replaced);
            assert_eq!(named(&server, UNDO, false).await?.len(), 1);
            server.sh(&format!("chmod 755 {TREE}; [ ! -L {folder}/record ]"))?;
            assert_eq!(read(&server, "a.txt").as_deref(), Some("one\n"));
        } else {
            server.sh(&format!(
                "git -C repo worktree lock --reason mine ../{TREE}"
            ))?;
            server.sh(&format!("echo work > {TREE}/a.txt"))?;
            drop(replaced);
            assert_eq!(named(&server, UNDO, false).await?.len(), 1);
            server.sh(&format!("[ -f {folder}/changed/.git-was ]"))?;
        }
        let is_locked = if way == "person" { "= mine" } else { "= ''" };
        server.sh(&format!(
            "[ \"$(cat {record}/locked 2> /dev/null)\" {is_locked} ]; [ ! -e {record}/talia-lock ]"
        ))?;
    }
    Ok(())
}

/// It can be on a disk that is away, or have been moved: only a person knows that it is
/// gone for good.
#[tokio::test]
async fn a_lock_stays_when_nothing_says_what_it_is_for() -> Result<()> {
    let server = server().await?;
    leave_files(&server)?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    // The ref for the commit cannot be made beside this one.
    server.sh(&format!(
        "git -C repo update-ref refs/talia/undo one
         cd {TREE}; git checkout -q --detach; echo work > a.txt; git commit -qam work"
    ))?;
    drop(replaced);
    assert_eq!(named(&server, UNDO, false).await?.len(), 1);
    let folder = aside(&server)?[0].clone();
    let folder = folder.display();
    server.sh(&format!(
        "rm -r {TREE}; git -C repo update-ref -d refs/talia/undo"
    ))?;
    let work = "git --git-dir=repo/.git/worktrees/one log -1 --format=%s";
    let thread = thread(&server)?;
    let turn = async || {
        let restored = server.restores.restore(&thread).await;
        restored.map_or_else(|error| error.to_string(), |()| String::new())
    };
    let undo = async || {
        let lease = Some(Arc::new(FolderLease::new(())));
        let attempt = only_attempt();
        let made = { &server.restores }.make_again_for_undo(
            &thread,
            MissingWorktree::Gone,
            lease,
            attempt,
        );
        let error = made.await.err().map(|error| {
            let shown = error.downcast_ref::<WorktreeLocked>();
            shown.map_or_else(|| "git's".to_owned(), ToString::to_string)
        });
        error.unwrap_or_default()
    };

    // An empty folder where the disk was, the worktrees moved, or only this folder.
    for (away, back) in [
        ("mv other away; mkdir other", "rm -r other; mv away other"),
        (
            "cd other; mv worktrees away",
            "cd other; rm -r worktrees; mv away worktrees",
        ),
        (
            &format!("mv {folder} away") as &str,
            &format!("mv away {folder}") as &str,
        ),
    ] {
        server.sh(away)?;
        for said in [turn().await, undo().await] {
            assert!(said.contains(&format!("{}/{TREE}", server.root)), "{said}");
            assert!(said.contains("was not found beside it"), "{said}");
        }
        server.sh(&format!("[ \"$({work})\" = work ]; {back}"))?;
    }
    // The lock of a person says something else.
    let lock = "repo/.git/worktrees/one/locked";
    server.sh(&format!(
        "mv {folder} away; cp {lock} ours; echo mine > {lock}"
    ))?;
    let said = turn().await;
    assert!(said.ends_with(&format!("{TREE}.")), "{said}");
    assert_eq!(undo().await, "git's");
    server.sh(&format!("[ $(cat {lock}) = mine ]; mv ours {lock}"))?;

    // What it says to do helps, also beside a folder that nobody can read.
    let said = turn().await;
    let commands: Vec<_> = said.split('`').skip(1).step_by(2).collect();
    let [keep, unlock] = commands[..] else {
        panic!("{said}")
    };
    assert!(unlock.contains(" worktree unlock "), "{said}");
    server.sh(&format!(
        "{keep}; {unlock}; [ $(git -C repo log -1 --format=%s rescued) = work ]
         mkdir {folder}; chmod 000 {folder}"
    ))?;
    assert_eq!(turn().await, "");
    server.sh(&format!("[ ! -e {lock} ]; [ -f {TREE}/a.txt ]"))?;
    Ok(())
}

/// An undo that could not save [`WORK`] in the checkout that gave way, which is only
/// in the folder that this answers and in git's record. Now it could.
async fn not_saved(server: &Server) -> Result<PathBuf> {
    server.sh(SUBMODULE)?;
    leave_files(server)?;
    let replaced = made(server, MissingWorktree::Leftover).await?;
    server.sh(&format!(
        "git -C repo update-ref refs/talia/undo one; cd {TREE}; {WORK}"
    ))?;
    drop(replaced);
    assert_eq!(named(server, UNDO, false).await?.len(), 1);
    server.sh(&format!(
        "rm -r {TREE}; git -C repo update-ref -d refs/talia/undo"
    ))?;
    Ok(aside(server)?[0].clone())
}

/// The start of a turn, and what it says if it does not work.
async fn turn_in(server: &Server, project: &str) -> Result<String> {
    let thread = thread_at(project, Some("one"), &format!("{}/{TREE}", server.root))?;
    let restored = server.restores.restore(&thread).await;
    Ok(restored.map_or_else(|error| error.to_string(), |()| String::new()))
}

/// Git's record then says that the worktree is somewhere else.
#[tokio::test]
async fn a_checkout_is_saved_when_its_folders_were_moved() -> Result<()> {
    for moved in [
        "mv other/worktrees disk; ln -s ../disk other/worktrees",
        "git -C $(echo $PWD/other/worktrees/repo/.replaced-one-*)/changed worktree repair",
    ] {
        let server = server().await?;
        not_saved(&server).await?;
        server.sh(moved)?;
        assert_eq!(turn_in(&server, "project").await?, "", "{moved}");
        is_saved(&server)?;
    }
    Ok(())
}

/// The person took it out, or nobody can read it now.
#[tokio::test]
async fn commits_are_saved_without_the_checkout_that_they_were_made_in() -> Result<()> {
    let server = server().await?;
    let folder = not_saved(&server).await?;
    let folder = folder.display();
    server.sh(&format!("chmod 000 {folder}/changed"))?;
    let said = turn_in(&server, "project").await?;
    assert!(said.contains("could not be saved"), "{said}");
    server.sh(&format!(
        "[ -f repo/.git/worktrees/one/locked ]; chmod 700 {folder}/changed; mv {folder}/changed away"
    ))?;
    assert_eq!(turn_in(&server, "project").await?, "");
    assert_eq!(named(&server, "command:next", false).await?.len(), 1);
    server.sh(&format!(
        "mv away {folder}/changed; mv {folder}/changed/.git {folder}/changed/.git-was"
    ))?;
    is_saved(&server)?;
    // One that is long done with does not matter, also if it cannot be read.
    server.sh(&format!("rm -r {TREE}; chmod 000 {folder}/changed"))?;
    assert_eq!(turn_in(&server, "project").await?, "");
    server.sh(&format!("chmod 700 {folder}/changed"))?;
    Ok(())
}

/// The link can lead to what git has of a later worktree, if a person removed the lock
/// and git's record right after it was saved.
#[tokio::test]
async fn what_was_saved_is_not_replaced_by_what_is_saved_later() -> Result<()> {
    let server = server().await?;
    let folder = not_saved(&server).await?;
    let folder = folder.display();
    let link = format!("ln -s $PWD/repo/.git/worktrees/one {folder}/record");
    assert_eq!(turn_in(&server, "project").await?, "");
    // The same again, as after a kill before the lock went, changes nothing.
    server.sh(&format!(
        "{link}; git -C {TREE} checkout -q $(git -C repo for-each-ref --format='%(objectname)' refs/talia)
         rm -r {TREE} repo/.git/worktrees/one/modules"
    ))?;
    assert_eq!(turn_in(&server, "project").await?, "");
    server.sh("[ $(git -C repo for-each-ref refs/talia | wc -l) = 1 ]")?;
    for (nth, name) in [("-2", "second"), ("-3", "third")] {
        server.sh(&format!(
            "{link}; cd {TREE}; git checkout -q --detach; echo {name} > a.txt
             git commit -qam {name}; cd sub; git checkout -q -b {name}; echo {name} > x
             git commit -qam {name}; cd ..; rm -r $PWD"
        ))?;
        assert_eq!(turn_in(&server, "project").await?, "", "{name}");
        is_saved(&server)?;
        server.sh(&format!(
            "[ ! -L {folder}/record ]; random=$(echo {folder} | sed 's/.*-//')
             [ $(git -C repo log -1 --format=%s refs/talia/undo/$random{nth}) = {name} ]
             [ $(git --git-dir={folder}/modules{nth}/sub --work-tree=. log -1 --format=%s {name}) = {name} ]"
        ))?;
    }
    // Also the last of them is no rest that nobody needs.
    server.sh(&format!("rm -r {folder}/changed {folder}/modules"))?;
    assert_eq!(named(&server, "command:next", false).await?.len(), 1);
    Ok(())
}

/// Whose record a `.git` that is a folder, or that nobody can read, has is not known.
#[tokio::test]
async fn in_doubt_nothing_is_taken_from_git() -> Result<()> {
    for there in [
        "git init -q",
        "git -C $OLDPWD/repo rev-parse HEAD > .git; chmod 000 .git",
    ] {
        let server = server().await?;
        let folder = not_saved(&server).await?;
        let folder = folder.display();
        server.sh(&format!("mkdir {TREE}; cd {TREE}; {there}"))?;
        assert!(made(&server, MissingWorktree::SetAside).await?.is_none());
        server.sh(&format!(
            "[ -f repo/.git/worktrees/one/locked ]; [ -f {folder}/changed/.git ]
             [ -L {folder}/record ]; rm -rf {TREE}"
        ))?;
        assert_eq!(turn_in(&server, "project").await?, "", "{there}");
        is_saved(&server)?;
    }
    Ok(())
}

/// Git answers with a path from where the link leads.
#[tokio::test]
async fn a_project_can_be_a_link_into_its_repository() -> Result<()> {
    let server = server().await?;
    server.sh(
        "cd repo; git checkout -q one; mkdir -p packages/app; echo x > packages/app/x
         git add -A; git commit -qm app; git checkout -q -; git merge -q one
         ln -s repo/packages/app ../linked",
    )?;
    server.project("linked", "linked", &json!([])).await?;
    leave_files(&server)?;
    let replaced = made(&server, MissingWorktree::Leftover).await?;
    server.sh(&format!("cd {TREE}; echo work > a.txt"))?;
    drop(replaced);
    assert_eq!(named(&server, UNDO, false).await?.len(), 1);
    let folder = aside(&server)?[0].clone();
    server.sh(&format!(
        "[ -f {0}/changed/.git-was ]; [ ! -L {0}/record ]; rm -r {TREE}",
        folder.display()
    ))?;
    assert_eq!(turn_in(&server, "linked").await?, "");
    server.sh(&format!("[ -f {TREE}/a.txt ]"))
}

/// A clone can have a record of the same name for the same worktree, also in the place
/// of a repository that is away.
#[tokio::test]
async fn the_record_of_another_repository_is_left_alone() -> Result<()> {
    for (clone, project) in [("clone", "clone"), ("repo", "project")] {
        let server = server().await?;
        let folder = not_saved(&server).await?;
        let folder = folder.display();
        let record = format!("{clone}/.git/worktrees/one");
        server.sh(&format!(
            "mv repo away; git clone -q away {clone}; git -C {clone} branch one origin/one
             git -C {clone} worktree add -q ../{TREE} one 2> /dev/null
             git -C {TREE} submodule --quiet update --init; rm -r {TREE}
             printf 'an undo of talia moves this checkout other' > {record}/locked"
        ))?;
        if project == "clone" {
            server.project("clone", "clone", &json!([])).await?;
        }
        let said = turn_in(&server, project).await?;
        assert!(said.contains("was not found beside it"), "{said}");
        server.sh(&format!(
            "[ -d {record}/modules/sub ]; [ -L {folder}/record ]; [ ! -e {folder}/modules ]
             grep -q other {record}/locked"
        ))?;
        if project == "clone" {
            server.sh(&format!("rm {record}/locked"))?;
            assert_eq!(turn_in(&server, "clone").await?, "");
            server.sh(&format!("[ ! -e {folder}/modules ]; rm -r {TREE}"))?;
        }
        server.sh(&format!("mv {clone} clone.away; mv away repo"))?;
        assert_eq!(turn_in(&server, "project").await?, "");
        is_saved(&server)?;
    }
    Ok(())
}

/// What git knows of the checkout is not where the links lead any more.
#[tokio::test]
async fn a_checkout_is_saved_when_its_repository_was_moved() -> Result<()> {
    for way in ["turn", "undo", "away"] {
        let server = server().await?;
        server.sh(SUBMODULE)?;
        leave_files(&server)?;
        let replaced = made(&server, MissingWorktree::Leftover).await?;
        server.sh(&format!(
            "git -C repo update-ref refs/talia/undo one; cd {TREE}; {WORK}"
        ))?;
        drop(replaced);
        assert_eq!(named(&server, UNDO, false).await?.len(), 1);
        let folder = aside(&server)?[0].clone();
        server.sh(&format!(
            "rm -r {TREE}; git -C repo update-ref -d refs/talia/undo; mv repo moved"
        ))?;
        let path = format!("{}/{TREE}", server.root);
        if way == "away" {
            // Meanwhile the project has another repository, and works.
            server.sh("git clone -q moved clone; git -C clone branch one origin/one")?;
            server.project("clone", "clone", &json!([])).await?;
            let thread = thread_at("clone", Some("one"), &path)?;
            let restored = server.restores.restore(&thread).await;
            restored.map_err(|error| anyhow!("{error}"))?;
            server.sh(&format!("[ -f {TREE}/a.txt ]; rm -r {TREE}"))?;
        }
        server.project("moved", "moved", &json!([])).await?;
        let thread = thread_at("moved", Some("one"), &path)?;
        if way == "undo" {
            let lease = Some(Arc::new(FolderLease::new(())));
            let missing = MissingWorktree::Gone;
            let made =
                { &server.restores }.make_again_for_undo(&thread, missing, lease, only_attempt());
            made.await.map_err(|error| anyhow!("{error}"))?;
        } else {
            let restored = server.restores.restore(&thread).await;
            restored.map_err(|error| anyhow!("{error}"))?;
        }
        server.sh("[ ! -e moved/.git/worktrees/one/locked ]; ln -s moved repo")?;
        is_saved(&server)?;
        server.sh(&format!(
            "cd {}; [ ! -L record ]; [ -f changed/sub/.git-was ]",
            folder.display()
        ))?;
    }
    Ok(())
}

/// A worktree made since at the same place has the same record.
#[tokio::test]
async fn the_submodules_of_a_later_worktree_stay_where_they_are() -> Result<()> {
    let server = server().await?;
    server.sh(SUBMODULE)?;
    leave_files(&server)?;
    killed(made(&server, MissingWorktree::Leftover).await?)?;
    server.sh(&format!(
        "cd {TREE}/..; changed=$(echo $PWD/.replaced-one-*)/changed; mv one $changed
         cd {}/repo; git worktree prune; git worktree add -q ../{TREE} one
         git -C ../{TREE} submodule --quiet update --init",
        server.root
    ))?;
    let replaced = made(&server, MissingWorktree::SetAside).await?;
    let folder = aside(&server)?[0].clone();
    assert!(folder.join("changed/.git-was").exists());
    assert!(!folder.join("modules").exists());
    server.sh(&format!("git -C {TREE}/sub log -1 --format=%s > /dev/null"))?;
    drop(replaced);
    Ok(())
}

/// Those that no message has named come first, and only the named ones are marked.
#[tokio::test]
async fn folders_that_were_not_named_are_named_by_a_later_undo() -> Result<()> {
    let server = server().await?;
    let id = thread(&server)?.id;
    server.sh(&format!("git -C repo worktree add -q ../{TREE} one"))?;
    for random in ["a", "b", "c", "d", "e"] {
        let script = "mkdir ../kept; echo x > ../kept/x; rmdir ../folder";
        leave_aside(&server, random, id.as_str(), script)?;
    }
    let (thread, mut all) = (thread(&server)?, Vec::new());
    for (request, only_new, expected) in [
        ("command:one", false, (3, 2)),
        ("command:one", true, (3, 2)),
        ("command:two", true, (2, 0)),
        ("command:three", true, (0, 0)),
        ("command:three", false, (3, 2)),
    ] {
        let request_id = CommandId::new(request)?;
        let kept = { &server.restores }.kept_by_undos(&thread, &request_id, only_new, 3);
        let kept = kept.await;
        assert_eq!((kept.named.len(), kept.more), expected, "{request}");
        if request != "command:three" {
            all.extend(kept.named);
        }
    }
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 5);
    Ok(())
}
