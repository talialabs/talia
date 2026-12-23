//! What a new worktree records of its base, and what taking one back may
//! delete or forget.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde_json::{Value, json};
use talia_kernel::{WantedWorktree, WorktreeAttempt};
use talia_model::{ProjectId, ThreadId};

use crate::fixture::Server;
use crate::task_losses::{PROJECT, made_path, repository};

fn launch(server: &Server, base: &str, branch: &str) -> Result<Arc<dyn WorktreeAttempt>> {
    let wanted = WantedWorktree {
        base_ref: base.to_owned(),
        branch: Some(branch.to_owned()),
        ..WantedWorktree::default()
    };
    Ok(server.launches.begin(
        &ThreadId::new("thread:launch")?,
        &ProjectId::new(PROJECT)?,
        wanted,
    ))
}

/// A repository with a branch `develop` besides the default one. Its `origin`
/// is at a host of this forge that resolves nowhere.
fn with_develop(server: &Server, folder: &str, forge: &str) -> Result<()> {
    repository(server, folder)?;
    server.sh(&format!(
        "git -C {folder} branch develop
         git -C {folder} remote add origin https://{forge}.invalid/example/shop.git"
    ))
}

/// The base `gh pr create` would take for `branch`; empty when none is written.
fn gh_base(server: &Server, folder: &str, branch: &str) -> Result<String> {
    let line = format!("git -C {folder} config branch.{branch}.gh-merge-base || true");
    Ok(server.output(&line)?.trim().to_owned())
}

fn create_from_develop(folder: &str, branch: &str) -> Value {
    json!({
        "cwd": folder,
        "refName": "develop",
        "newRefName": branch,
        "baseRefName": "develop",
        "path": null,
    })
}

#[tokio::test]
async fn gh_is_told_the_base_of_a_new_worktree() -> Result<()> {
    let server = Server::new(json!({})).await?;
    with_develop(&server, "shop", "github")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let shop = format!("{}/shop", server.root);

    let payload = create_from_develop(&shop, "panel");
    made_path(&server.call("vcs.createWorktree", payload).await)?;
    assert_eq!(gh_base(&server, "shop", "panel")?, "develop");

    let made = launch(&server, "develop", "launched")?.create().await;
    made.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert_eq!(gh_base(&server, "shop", "launched")?, "develop");
    Ok(())
}

#[tokio::test]
async fn gh_is_told_the_base_in_each_repository_of_a_task_folder() -> Result<()> {
    let server = Server::new(json!({})).await?;
    for folder in ["shop", "shop/api"] {
        with_develop(&server, folder, "github")?;
    }
    server.project(PROJECT, "shop", &json!([])).await?;
    let made = launch(&server, "develop", "task")?.create().await;
    made.map_err(|it| anyhow::anyhow!("{it}"))?;
    for folder in ["shop", "shop/api"] {
        assert_eq!(gh_base(&server, folder, "task")?, "develop", "{folder}");
    }
    Ok(())
}

#[tokio::test]
async fn another_forge_gets_no_base_for_gh() -> Result<()> {
    let server = Server::new(json!({})).await?;
    with_develop(&server, "shop", "gitlab")?;
    server.project(PROJECT, "shop", &json!([])).await?;
    let made = launch(&server, "develop", "task")?.create().await;
    made.map_err(|it| anyhow::anyhow!("{it}"))?;
    assert_eq!(gh_base(&server, "shop", "task")?, "");
    Ok(())
}

/// The project `shop/app`, to which `shop/lib` was added.
async fn project_with_lib(server: &Server) -> Result<()> {
    repository(server, "shop/app")?;
    repository(server, "shop/lib")?;
    let lib = json!([{ "path": format!("{}/shop/lib", server.root), "name": "lib" }]);
    server.project(PROJECT, "shop/app", &lib).await
}

/// The cancel lands before git was asked for the branch in `trapped`, and
/// another program has just made one of that name there.
async fn cancel_beside_another_program(trapped: &str) -> Result<()> {
    let bin = tempfile::tempdir()?;
    let path = std::env::var("PATH")?;
    let path = format!("{}:{path}", bin.path().display());
    let server = Server::with(json!({}), &[("PATH", &path)]).await?;
    project_with_lib(&server).await?;

    let root = &server.root;
    server.sh("mkfifo reached")?;
    let git = server.output("command -v git")?;
    let git = git.trim();
    let script = format!(
        "#!/bin/sh
case \"$PWD: $* \" in
  \"{root}/{trapped}: \"*\"worktree add -h \"*)
    '{git}' -C '{root}/{trapped}' branch task
    echo > '{root}/reached'
    exec sleep 600 ;;
esac
exec '{git}' \"$@\"
"
    );
    let fake = bin.path().join("git");
    std::fs::write(&fake, script)?;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))?;

    let attempt = launch(&server, "main", "task")?;
    let cancel = async {
        let reached = tokio::fs::read(format!("{root}/reached")).await;
        attempt.cancel();
        reached
    };
    let (made, reached) = tokio::join!(attempt.create(), cancel);
    reached?;
    assert!(made.is_err(), "cancelled");

    for folder in ["shop/app", "shop/lib"] {
        let left = server.output(&format!("git -C {folder} branch --list task"))?;
        let expected = if folder == trapped { "  task\n" } else { "" };
        assert_eq!(left, expected, "{folder}");
    }
    Ok(())
}

#[tokio::test]
async fn a_cancel_leaves_a_branch_of_another_program_in_an_added_repository() -> Result<()> {
    cancel_beside_another_program("shop/lib").await
}

#[tokio::test]
async fn a_cancel_leaves_a_branch_of_another_program_in_the_projects_repository() -> Result<()> {
    cancel_beside_another_program("shop/app").await
}

#[tokio::test]
async fn a_launch_that_cannot_take_everything_back_says_so() -> Result<()> {
    let server = Server::new(json!({})).await?;
    project_with_lib(&server).await?;
    let attempt = launch(&server, "main", "task")?;
    let made = attempt.create().await;
    let made = made.map_err(|it| anyhow::anyhow!("{it}"))?;
    // Beside the project folder, so that one goes and this one stays.
    let lib = Path::new(&made.path).with_file_name("lib");
    server.sh(&format!(
        "git -C shop/lib worktree lock '{}'",
        lib.display()
    ))?;

    assert!(!attempt.discard().await, "a checkout is left");
    assert!(lib.join(".git").is_file());
    Ok(())
}
