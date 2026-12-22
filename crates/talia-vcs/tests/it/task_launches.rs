//! What launches ask of task folders: names that do not clash, and which
//! repositories a delegated child gets.

use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};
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

    let child = server
        .launches
        .child_worktree(&project, Some(&parent), Some("task"));
    let child = child.await.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert_eq!(child.repositories, Some(vec![format!("{shop}/r2")]));
    // Each starts from the parent's branch where it has it.
    assert_eq!(child.base_ref, "task");
    assert!(!child.discovered_optional);
    Ok(())
}

#[tokio::test]
async fn nobody_is_there_to_choose_so_all_repositories_are_taken() -> Result<()> {
    let (server, shop) = plain_folder(9).await?;
    let project = ProjectId::new(PROJECT)?;
    let child = server.launches.child_worktree(&project, None, None);
    let child = child.await.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert_eq!(child.repositories.map(|it| it.len()), Some(9));
    assert!(child.discovered_optional);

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
