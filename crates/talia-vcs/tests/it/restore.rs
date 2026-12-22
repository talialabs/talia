//! Which missing worktrees are made again. How is compared with upstream by the
//! cases `launch-restored*`.

use std::io::{BufRead as _, BufReader, Read as _};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use serde_json::json;
use talia_kernel::WantedWorktree;
use talia_model::Thread;
use talia_store::Query as _;

use crate::fixture::Server;

async fn server() -> Result<Server> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; git -C repo commit -q --allow-empty -m one; git -C repo branch one",
    )?;
    server.project("project", "repo", &json!([])).await?;
    Ok(server)
}

fn thread(server: &Server, project: &str, branch: Option<&str>, folder: &str) -> Result<Thread> {
    thread_at(project, branch, &format!("{}/{folder}", server.root))
}

pub fn thread_at(project: &str, branch: Option<&str>, worktree: &str) -> Result<Thread> {
    let at = "2026-01-01T00:00:00.000Z";
    Ok(serde_json::from_value(json!({
        "createdBy": "user", "creationSource": "web", "id": "t", "projectId": project,
        "title": "t", "providerInstanceId": "claudeAgent",
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-haiku-4-5"},
        "runtimeMode": "full-access", "interactionMode": "default", "branch": branch,
        "worktreePath": worktree, "pullRequests": [],
        "activeProviderThreadId": null,
        "lineage": {"parentThreadId": null, "relationshipToParent": null, "rootThreadId": "t"},
        "forkedFrom": null, "createdAt": at, "updatedAt": at, "archivedAt": null,
        "settledOverride": null, "settledAt": null, "snoozedUntil": null, "snoozedAt": null,
        "lastVisitedAt": null, "deletedAt": null,
    }))?)
}

/// Whether the folder is there after a restore.
async fn comes_back(
    server: &Server,
    project: &str,
    branch: Option<&str>,
    folder: &str,
) -> Result<bool> {
    let thread = thread(server, project, branch, folder)?;
    let restored = server.restores.restore(&thread).await;
    restored.map_err(|error| anyhow!("{error}"))?;
    Ok(Path::new(&server.root).join(folder).exists())
}

#[tokio::test]
async fn an_imported_thread_gets_its_worktree_back_where_it_was() -> Result<()> {
    let server = server().await?;
    let folder = "other/worktrees/repo/one";
    assert!(comes_back(&server, "project", Some("one"), folder).await?);
    server.sh("[ $(git -C other/worktrees/repo/one branch --show-current) = one ]")?;
    Ok(())
}

#[tokio::test]
async fn other_folders_are_left_alone() -> Result<()> {
    let server = server().await?;
    for folder in [
        "mine/repo/one",
        "other/one",
        "other/worktrees/repo/more/one",
    ] {
        assert!(
            !comes_back(&server, "project", Some("one"), folder).await?,
            "{folder}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn so_is_a_task_folder_that_this_server_could_not_have_made() -> Result<()> {
    let server = server().await?;
    let folder = "other/worktrees/task/repo";
    let root = format!("{}/other/worktrees/task", server.root);
    let made = server.store.write(move |tx| {
        tx.run(
            "INSERT INTO task_folders (root, real_root, project_id, project_root, anchor,
               project_path, project_is_worktree, created_at)
             VALUES (?1, ?1, 'project', 'x', 'x', ?1 || '/repo', 1, 'x')",
            [root],
        )
    });
    made.await.map_err(|error: talia_store::Error| error)?;
    assert!(!comes_back(&server, "project", Some("one"), folder).await?);
    Ok(())
}

#[tokio::test]
async fn threads_that_share_a_worktree_can_ask_at_once() -> Result<()> {
    let server = server().await?;
    let back = || comes_back(&server, "project", Some("one"), "other/worktrees/repo/one");
    let (first, second) = tokio::join!(back(), back());
    assert!(first? && second?);
    Ok(())
}

#[tokio::test]
async fn a_scratch_folder_comes_back_empty() -> Result<()> {
    let server = server().await?;
    server
        .project("scratch", "other/scratch", &json!([]))
        .await?;
    assert!(comes_back(&server, "scratch", None, "other/scratch/a").await?);
    assert!(!comes_back(&server, "scratch", None, "other/scratch/a/b").await?);
    assert!(!comes_back(&server, "project", None, "other/scratch/b").await?);
    Ok(())
}

#[tokio::test]
async fn a_stop_ends_git_and_its_hooks_and_leaves_the_checkout_to_be_finished() -> Result<()> {
    let server = server().await?;
    // The hook holds the pipe open for as long as any process of it lives.
    server.sh(
        "mkfifo alive; printf '#!/bin/sh\\nexec 4>\"%s/alive\"\\necho ready >&4\\nexec sleep 30\\n' \"$PWD\" \
           > repo/.git/hooks/post-checkout; chmod +x repo/.git/hooks/post-checkout",
    )?;
    let folder = "other/worktrees/repo/one";
    let thread = thread(&server, "project", Some("one"), folder)?;
    let pipe = format!("{}/alive", server.root);
    let hook_runs = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
        let mut pipe = BufReader::new(std::fs::File::open(pipe)?);
        pipe.read_line(&mut String::new())?;
        Ok(pipe)
    });
    let mut pipe = tokio::select! {
        done = server.restores.restore(&thread) => return Err(anyhow!("it did not wait: {done:?}")),
        pipe = hook_runs => pipe??,
    };
    // The restore was dropped just now, which ends the hook and closes the pipe.
    let ended = tokio::task::spawn_blocking(move || pipe.read_to_end(&mut Vec::new()));
    tokio::time::timeout(Duration::from_secs(10), ended).await???;

    let mark = Path::new(&server.root).join("repo/.git/worktrees/one/t3-submodules-pending");
    let mut looked = 0;
    while !mark.exists() {
        looked += 1;
        assert!(looked < 1_000_000, "the cut-off checkout was not noted");
        tokio::task::yield_now().await;
    }
    assert!(Path::new(&server.root).join(folder).join(".git").exists());

    server.sh("rm repo/.git/hooks/post-checkout")?;
    let again = server.restores.restore(&thread).await;
    again.map_err(|error| anyhow!("{error}"))?;
    assert!(!mark.exists());
    Ok(())
}

/// A task folder for a branch `task` with the worktrees of `shop` and of the
/// repository `api` in it, and the thread that works there.
async fn task(server: &Server, shop_is_repository: bool) -> Result<(String, Thread)> {
    if shop_is_repository {
        server.sh(
            "git init -q shop; echo /api/ > shop/.gitignore; git -C shop add .gitignore; \
             git -C shop commit -q -m one",
        )?;
    }
    server.sh("git init -q shop/api; git -C shop/api commit -q --allow-empty -m one")?;
    server.project("shop", "shop", &json!([])).await?;
    let wanted = WantedWorktree {
        base_ref: "main".to_owned(),
        branch: Some("task".to_owned()),
        ..WantedWorktree::default()
    };
    let thread = talia_kernel::testing::id("t");
    let project = talia_kernel::testing::id("shop");
    let attempt = server.launches.begin(&thread, &project, wanted);
    let made = attempt.create().await.map_err(anyhow::Error::msg)?;
    let thread = thread_at("shop", Some("task"), &made.path)?;
    Ok((made.path, thread))
}

async fn restore(server: &Server, thread: &Thread) -> Result<()> {
    let restored = server.restores.restore(thread).await;
    restored.map_err(|error| anyhow!("{error}"))
}

#[tokio::test]
async fn a_task_folder_gets_back_the_repository_it_lost() -> Result<()> {
    let server = Server::new(json!({})).await?;
    let (made, thread) = task(&server, true).await?;
    let api = format!("{made}/api");
    assert_eq!(server.restores.removed(&thread).await, None);

    server.sh(&format!("git -C shop/api worktree remove '{api}'"))?;
    assert_eq!(server.restores.removed(&thread).await, Some(api.clone()));
    restore(&server, &thread).await?;
    server.sh(&format!(
        "[ $(git -C '{api}' branch --show-current) = task ]"
    ))?;

    // The branch is checked out elsewhere now, and the error says which
    // checkout cannot come back.
    server.sh(&format!(
        "git -C shop/api worktree remove '{api}'; git -C shop/api switch -q task"
    ))?;
    let refused = restore(&server, &thread)
        .await
        .err()
        .context("it came back")?;
    assert_eq!(
        refused.to_string(),
        format!("Could not recreate the worktree for branch 'task' at {api}.")
    );

    // A checkout that someone else made there is not worked in.
    server.sh(&format!("git init -q '{api}'"))?;
    let refused = restore(&server, &thread)
        .await
        .err()
        .context("it was taken")?;
    assert_eq!(
        refused.to_string(),
        "The api folder holds a separate checkout instead of the thread's worktree. \
         Move it away and try again."
    );
    Ok(())
}

#[tokio::test]
async fn the_folder_of_a_plain_project_comes_back_with_its_links() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh("mkdir shop; echo notes > shop/notes")?;
    let (made, thread) = task(&server, false).await?;

    server.sh(&format!("rm -rf '{made}'; git -C shop/api worktree prune"))?;
    assert_eq!(server.restores.removed(&thread).await, Some(made.clone()));
    restore(&server, &thread).await?;
    server.sh(&format!(
        "[ -L '{made}/notes' ]; [ $(git -C '{made}/api' branch --show-current) = task ]"
    ))?;
    Ok(())
}
