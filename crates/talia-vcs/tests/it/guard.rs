//! A checkout in which a run works is not switched, and a worktree that is still
//! used is not removed.

use anyhow::Result;
use serde_json::{Value, json};

use crate::fixture::Server;

async fn server() -> Result<Server> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; cd repo; git commit -q --allow-empty -m one; git branch other; \
               git branch third; git worktree add -q ../wt third; mkdir inside; \
               git init -q nested",
    )?;
    server.project("project", "repo", &json!([])).await?;
    server.project("inside", "repo/inside", &json!([])).await?;
    server.project("nested", "repo/nested", &json!([])).await?;
    Ok(server)
}

async fn switched(server: &Server) -> Value {
    let cwd = format!("{}/repo", server.root);
    let payload = json!({ "cwd": cwd, "refName": "other" });
    let exit = server.call("vcs.switchRef", payload).await;
    match exit["cause"][0]["error"]["detail"].as_str() {
        Some(detail) => detail.into(),
        None => exit["value"]["refName"].clone(),
    }
}

const BUSY: &str = "'Works' is still working in this checkout. Wait for it to finish, or use a \
                    worktree for a separate branch.";

#[tokio::test]
async fn a_run_in_the_project_folder_keeps_its_branch() -> Result<()> {
    let server = server().await?;
    server.thread("Works", "project", None, "running").await?;
    assert_eq!(switched(&server).await, BUSY);
    Ok(())
}

#[tokio::test]
async fn so_does_one_in_a_folder_inside() -> Result<()> {
    let server = server().await?;
    server.thread("Works", "inside", None, "waiting").await?;
    assert_eq!(switched(&server).await, BUSY);
    Ok(())
}

#[tokio::test]
async fn others_do_not_matter() -> Result<()> {
    let server = server().await?;
    let worktree = format!("{}/wt", server.root);
    server.thread("Rests", "project", None, "completed").await?;
    server.thread("Waits", "project", None, "queued").await?;
    server
        .thread("Elsewhere", "project", Some(&worktree), "running")
        .await?;
    server
        .thread("Own repository", "nested", None, "running")
        .await?;
    assert_eq!(switched(&server).await, "other");
    Ok(())
}

#[tokio::test]
async fn a_worktree_that_another_server_uses_is_not_removed() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; cd repo; git commit -q --allow-empty -m one; \
               git worktree add -q ../shared; git worktree add -q ../own",
    )?;
    let remove = async |name: &str| {
        let payload = json!({
            "cwd": format!("{}/repo", server.root),
            "path": format!("{}/{name}", server.root),
            "force": true,
        });
        server.call("vcs.removeWorktree", payload).await
    };
    let refused = remove("shared").await;
    assert_eq!(
        refused["cause"][0]["error"]["detail"],
        "The worktree is also used by the server that this data was imported from. Remove it \
         there."
    );
    let there = |name: &str| std::path::Path::new(&server.root).join(name).exists();
    assert!(there("shared"));
    assert_eq!(remove("own").await["_tag"], "Success");
    assert!(!there("own"));
    Ok(())
}
