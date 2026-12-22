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
    until(|| aside(&server).is_ok_and(|left| left.is_empty())).await;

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
        "cd {TREE}/..; rm -r .replaced-*; mkdir -p .replaced-one-two-abcd1234/folder"
    ))?;
    let thread = thread(&server)?;
    assert_eq!(server.restores.missing_for_undo(&thread, true).await, None);
    Ok(())
}
