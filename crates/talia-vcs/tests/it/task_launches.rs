//! What launches ask of task folders: names that do not clash, the
//! repositories of a parent's folder for its child, and all of them for a run
//! that nobody is there to choose for.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{RpcRequest, RpcSink, SinkClosed};
use talia_kernel::WantedWorktree;
use talia_model::{ProjectId, ThreadId};

use crate::fixture::Server;
use crate::task_losses::{PROJECT, made_path, repository, shop};

#[tokio::test]
async fn two_tasks_that_want_one_branch_name_both_get_one() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let second = made_path(&shop.create("second").await)?;
    let launches = &shop.server.launches;
    let (first, second) = tokio::join!(
        launches.rename_branch(&shop.made, "task", "shared"),
        launches.rename_branch(&second, "second", "shared"),
    );
    let mut names = [first, second].map(|it| it.map_err(|error| error.to_string()));
    names.sort();
    assert_eq!(names, [Ok("shared".to_owned()), Ok("shared-2".to_owned())]);
    Ok(())
}

/// A project folder that is no repository, with `count` of them inside.
async fn plain_folder(count: usize) -> Result<(Server, String)> {
    let server = Server::new(json!({})).await?;
    server.sh("mkdir shop")?;
    for number in 1..=count {
        repository(&server, &format!("shop/r{number}"))?;
    }
    server.project(PROJECT, "shop", &json!([])).await?;
    let folder = format!("{}/shop", server.root);
    Ok((server, folder))
}

fn repositories(exit: &Value) -> usize {
    let listed = exit["value"]["taskFolder"]["repositories"].as_array();
    listed.map_or(0, Vec::len)
}

#[tokio::test]
async fn a_child_takes_the_repositories_its_parent_chose() -> Result<()> {
    let (server, shop) = plain_folder(3).await?;
    let wanted = WantedWorktree {
        base_ref: "HEAD".to_owned(),
        branch: Some("task".to_owned()),
        repositories: Some(vec![format!("{shop}/r2")]),
        ..WantedWorktree::default()
    };
    let project = ProjectId::new(PROJECT)?;
    let attempt = server
        .launches
        .begin(&ThreadId::new("thread:parent")?, &project, wanted);
    let parent = attempt.create().await;
    let parent = parent.map_err(|it| anyhow::anyhow!("{it}"))?.path;

    let chosen = server.launches.child_repositories(&project, Some(&parent));
    let chosen = chosen.await.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert_eq!(chosen, Some(vec![format!("{shop}/r2")]));
    // Each starts from the parent's branch where it has it.
    let base = server
        .launches
        .base_of_child(&project, Some(&parent), Some("task"));
    let base = base.await.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert_eq!(base, "task");
    Ok(())
}

#[tokio::test]
async fn a_rename_of_a_task_folder_names_the_checkouts_it_takes_along() -> Result<()> {
    let (server, _) = plain_folder(2).await?;
    let wanted = WantedWorktree {
        base_ref: "HEAD".to_owned(),
        branch: Some("task".to_owned()),
        ..WantedWorktree::default()
    };
    let project = ProjectId::new(PROJECT)?;
    let attempt = server
        .launches
        .begin(&ThreadId::new("thread:parent")?, &project, wanted);
    let made = attempt.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?.path;

    let taken = server.launches.checkouts_renamed_with(&made).await;
    assert_eq!(taken, [format!("{made}/r1"), format!("{made}/r2")]);
    // One repository of the folder renames its own branch only.
    let one = format!("{made}/r1");
    let taken = server.launches.checkouts_renamed_with(&one).await;
    assert!(taken.is_empty(), "{taken:?}");
    Ok(())
}

#[tokio::test]
async fn nobody_is_there_to_choose_so_all_repositories_are_taken() -> Result<()> {
    let (server, _) = plain_folder(9).await?;
    let project = ProjectId::new(PROJECT)?;
    let wanted = WantedWorktree {
        base_ref: "HEAD".to_owned(),
        branch: Some("nightly".to_owned()),
        uncapped: true,
        ..WantedWorktree::default()
    };
    let attempt = server
        .launches
        .begin(&ThreadId::new("thread:nightly")?, &project, wanted);
    let made = attempt.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?.path;
    let payload = json!({ "worktreePath": made });
    let recorded = server.call("workspace.taskFolder", payload).await;
    assert_eq!(repositories(&recorded), 9, "{recorded}");
    assert!(Path::new(&made).join("r9/.git").is_file());
    Ok(())
}

/// Writes `repository`'s hook that runs after a checkout.
fn after_checkout(repository: &str, script: &str) -> Result<()> {
    let hook = format!("{repository}/.git/hooks/post-checkout");
    std::fs::write(&hook, format!("#!/bin/sh\n{script}\n"))?;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// What the thread's setup says of the checkout now.
async fn checkout_detail(server: &Server, thread: &str) -> Result<String> {
    struct First(Option<Value>);

    #[async_trait]
    impl RpcSink for First {
        async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
            self.0 = items.into_iter().next();
            Err(SinkClosed)
        }
    }

    let mut first = First(None);
    let payload = json!({ "threadId": thread });
    let request = RpcRequest::local("subscribeWorktreeSetup", payload);
    let asked = server.app.rpc.stream(request, &mut first).await;
    asked.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let snapshot = first.0.context("no setup")?;
    let stages = snapshot["stages"].as_array().context("no stages")?;
    let checkout = stages.iter().find(|stage| stage["id"] == "checkout");
    let detail = checkout.and_then(|stage| stage["detail"].as_str());
    Ok(detail
        .with_context(|| format!("no detail: {snapshot}"))?
        .to_owned())
}

#[tokio::test]
async fn four_repositories_are_checked_out_at_once() -> Result<()> {
    let (server, shop) = plain_folder(4).await?;
    // No checkout ends before all four have begun.
    let begun = format!("{}/begun", server.root);
    std::fs::create_dir(&begun)?;
    for number in 1..=4 {
        let wait = "until [ -e \"$0/1\" ] && [ -e \"$0/2\" ] && [ -e \"$0/3\" ] \
            && [ -e \"$0/4\" ]; do sleep 0.02; done";
        let script = format!(
            ": > '{begun}/{number}'\nexec perl -e 'alarm 10; exec @ARGV' sh -c '{wait}' '{begun}'"
        );
        after_checkout(&format!("{shop}/r{number}"), &script)?;
    }
    let project = ProjectId::new(PROJECT)?;
    let wanted = WantedWorktree {
        base_ref: "HEAD".to_owned(),
        branch: Some("task".to_owned()),
        ..WantedWorktree::default()
    };
    let attempt = server
        .launches
        .begin(&ThreadId::new("thread:launch")?, &project, wanted);
    let made = attempt.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?.path;
    let recorded = server
        .call("workspace.taskFolder", json!({ "worktreePath": made }))
        .await;
    assert_eq!(repositories(&recorded), 4, "{recorded}");
    Ok(())
}

#[tokio::test]
async fn a_repository_that_is_there_already_is_counted_as_done() -> Result<()> {
    let server = Server::new(json!({})).await?;
    for folder in ["shop", "shop/api", "shop/web"] {
        repository(&server, folder)?;
    }
    // The project's own checkout brings `web` along.
    let shop = format!("{}/shop", server.root);
    after_checkout(&shop, "mkdir -p web; echo > web/brought")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let wanted = WantedWorktree {
        base_ref: "main".to_owned(),
        branch: Some("task".to_owned()),
        ..WantedWorktree::default()
    };
    let project = ProjectId::new(PROJECT)?;
    let attempt = server
        .launches
        .begin(&ThreadId::new("thread:launch")?, &project, wanted);
    let made = attempt.create().await;
    made.map_err(|it| anyhow::anyhow!("{it}"))?;
    let detail = checkout_detail(&server, "thread:launch").await?;
    assert!(detail.ends_with("(2 of 2)"), "{detail}");
    Ok(())
}

#[tokio::test]
async fn a_repository_checked_out_in_the_folder_later_is_the_threads_too() -> Result<()> {
    let shop = shop(false, &[]).await?;
    let (server, made) = (&shop.server, &shop.made);
    // Cloned after the folder was made, then checked out as an agent does it.
    repository(server, "shop/web")?;
    server.sh(&format!(
        "git -C shop/web worktree add -q -b task '{made}/web'"
    ))?;
    let project = ProjectId::new(PROJECT)?;
    let told = server.folders.for_thread(&project, Some(made)).await;
    let told = told.map_err(|it| anyhow::anyhow!("{it}"))?;
    let folders: Vec<_> = told
        .folders
        .iter()
        .map(|it| (it.name.as_str(), it.path.clone()))
        .collect();
    let expected = [
        ("api", format!("{made}/api")),
        ("web", format!("{made}/web")),
    ];
    assert_eq!(folders, expected);
    assert!(told.extra_roots.is_empty(), "{:?}", told.extra_roots);
    Ok(())
}
