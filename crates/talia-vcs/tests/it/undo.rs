//! The worktree that an undo needs and that is gone, or that a failed removal
//! left without its checkout.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use serde_json::json;
use talia_kernel::{FolderLease, MissingWorktree, ReplacedFolder};
use talia_model::Thread;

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

async fn made(
    server: &Server,
    missing: MissingWorktree,
) -> Result<Option<Box<dyn ReplacedFolder>>> {
    let lease = Some(Arc::new(FolderLease::new(())));
    let (thread, restores) = (thread(server)?, &server.restores);
    let made = restores.make_again_for_undo(&thread, missing, lease).await;
    made.map_err(|error| anyhow!("{error}"))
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
    let kept = server.restores.kept_by_undos(&thread(&server)?).await;
    assert_eq!(kept, [""; 0]);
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
    let again = made(&server, MissingWorktree::SetAside).await?;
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
            "echo oldest > .env; echo 1 > oldest; echo oldest > a.txt; touch -d @1000 ../thread";
        leave_aside(&server, "aaaa", id.as_str(), old)?;
        let old = "echo older > .env; echo 2 > older; touch -d @2000 ../thread";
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
    let kept = server.restores.kept_by_undos(&thread(&server)?).await;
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
