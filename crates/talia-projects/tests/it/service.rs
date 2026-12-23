//! What the rest of the server asks the projects, and the bootstrap project.

use std::time::Duration;

use anyhow::{Result, anyhow};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_model::ProjectId;

use crate::fixture::Server;

fn create(command: &str, project: &str, root: String) -> Value {
    json!({
        "type": "project.create",
        "commandId": command,
        "projectId": project,
        "title": project,
        "workspaceRoot": root,
    })
}

fn delete(command: &str, project: &str) -> Value {
    json!({ "type": "project.delete", "commandId": command, "projectId": project })
}

async fn called(server: &Server, payload: Value) -> Result<Value> {
    server
        .mutate(payload)
        .await
        .map_err(|error| anyhow!("{error}"))
}

async fn folder(server: &Server, project: &str) -> Result<Option<String>> {
    let id = ProjectId::new(project)?;
    let found = server.folders.workspace_root(&id).await;
    found.map_err(|error| anyhow!("{error}"))
}

#[tokio::test]
async fn folders_shells_and_changes_follow_the_commands() -> Result<()> {
    let server = Server::new("a", false).await?;
    let root = &server.root;
    let mut changes = server.shells.changes(0);

    server.clock.set_millis(2_000).await;
    called(&server, create("c1", "later", format!("{root}/b"))).await?;
    server.clock.set_millis(1_000).await;
    called(&server, create("c2", "earlier", format!("{root}/a"))).await?;

    assert_eq!(folder(&server, "later").await?, Some(format!("{root}/b")));
    assert_eq!(folder(&server, "nope").await?, None);

    // Oldest first, not in the order they were added.
    let listed = server
        .shells
        .list()
        .await
        .map_err(|error| anyhow!("{error}"))?;
    let ids: Vec<&str> = listed.iter().map(|shell| shell.id.as_str()).collect();
    assert_eq!(ids, ["earlier", "later"]);

    let mut seen = Vec::new();
    for _ in 0..2 {
        let change = changes.next().await.ok_or_else(|| anyhow!("ended"))?;
        let change = change.map_err(|error| anyhow!("{error}"))?;
        seen.push((change.sequence, change.project_id, change.project.is_some()));
    }
    assert_eq!(
        seen,
        [
            (1, "later".to_owned(), true),
            (2, "earlier".to_owned(), true)
        ]
    );

    // A change that is committed while the stream waits for one.
    let waiting = tokio::spawn(async move { changes.next().await });
    called(&server, delete("d1", "later")).await?;
    let change = waiting.await?.ok_or_else(|| anyhow!("ended"))?;
    let change = change.map_err(|error| anyhow!("{error}"))?;
    assert_eq!((change.sequence, change.project_id.as_str()), (3, "later"));
    assert!(change.project.is_none());
    assert_eq!(folder(&server, "later").await?, None);
    // For a thread that is left in it, the folder is still known.
    let kept = |project| {
        let folders = &server.folders;
        async move {
            let id = ProjectId::new(project)?;
            let found = folders.workspace_root_also_deleted(&id).await;
            found.map_err(|error| anyhow!("{error}"))
        }
    };
    assert_eq!(kept("later").await?, Some(format!("{root}/b")));
    assert_eq!(kept("nope").await?, None);
    Ok(())
}

#[tokio::test]
async fn a_payload_that_is_no_mutation_is_a_defect() -> Result<()> {
    let server = Server::new("a", false).await?;
    let answer = server.mutate(json!({ "type": "project.nope" })).await;
    assert!(matches!(answer, Err(RpcError::Die(_))), "{answer:?}");
    Ok(())
}

/// Upstream's startup reads the projects, so the first client finds their
/// repositories looked up.
#[tokio::test]
async fn the_start_looks_the_repositories_up() -> Result<()> {
    let server = Server::new("a", false).await?;
    let mut created = server.shells.resolutions();
    called(&server, create("c1", "p", format!("{}/a", server.root))).await?;
    tokio::time::timeout(Duration::from_secs(10), created.next()).await?;

    // What the creation found is old by now.
    server.clock.set_millis(3_600_000).await;
    let mut started = server.shells.resolutions();
    server.start().await?;
    let root = tokio::time::timeout(Duration::from_secs(10), started.next()).await?;
    assert_eq!(root, Some(format!("{}/a", server.root)));
    Ok(())
}

#[tokio::test]
async fn the_start_adds_the_folder_it_runs_in_once() -> Result<()> {
    let server = Server::new("a", true).await?;
    server.start().await?;
    server.start().await?;
    let listed = server
        .shells
        .list()
        .await
        .map_err(|error| anyhow!("{error}"))?;
    let projects: Vec<_> = listed
        .iter()
        .map(|shell| (shell.title.as_str(), shell.workspace_root.as_str()))
        .collect();
    let folder = format!("{}/a", server.root);
    assert_eq!(projects, [("a", folder.as_str())]);
    Ok(())
}

#[tokio::test]
async fn the_start_skips_a_folder_the_rules_refuse() -> Result<()> {
    let server = Server::new("container", true).await?;
    server.start().await?;
    let listed = server
        .shells
        .list()
        .await
        .map_err(|error| anyhow!("{error}"))?;
    assert!(listed.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_start_adds_nothing_unless_asked() -> Result<()> {
    let server = Server::new("a", false).await?;
    server.start().await?;
    let listed = server
        .shells
        .list()
        .await
        .map_err(|error| anyhow!("{error}"))?;
    assert!(listed.is_empty());
    Ok(())
}

/// Another environment finds its own project here by the repository, so a page
/// waits for the repositories that are not known yet.
#[tokio::test]
async fn a_page_names_the_repositories() -> Result<()> {
    let server = Server::new("a", false).await?;
    let root = &server.root;
    let folder = format!("{root}/b");
    for arguments in [
        &["init", "--quiet"][..],
        &["remote", "add", "origin", "git@github.com:owner/thing.git"],
    ] {
        let git = tokio::process::Command::new("git")
            .args(["-C", &folder])
            .args(arguments)
            .status();
        assert!(git.await?.success());
    }
    server.clock.set_millis(1_000).await;
    called(&server, create("c1", "plain", format!("{root}/a"))).await?;
    server.clock.set_millis(2_000).await;
    called(&server, create("c2", "cloned", folder.clone())).await?;

    let page = async |cursor| {
        let page = server.folders.page(cursor, 1).await;
        let (projects, next) = page.map_err(|error| anyhow!("{error}"))?;
        let [project] = &projects[..] else {
            return Err(anyhow!("a page of one has {}", projects.len()));
        };
        let identity = project.repository_identity.clone().flatten();
        let key = identity.map(|identity| identity.canonical_key.to_string());
        Ok((project.id.to_string(), key, next))
    };
    assert_eq!(page(0).await?, ("plain".to_owned(), None, Some(1)));
    let key = Some("github.com/owner/thing".to_owned());
    assert_eq!(page(1).await?, ("cloned".to_owned(), key.clone(), None));
    assert_eq!(server.folders.repository_key(&folder).await, key);
    Ok(())
}

#[tokio::test]
async fn the_repositories_inside_a_project_are_tracked() -> Result<()> {
    let server = Server::new("a", false).await?;
    let root = format!("{}/shop", server.root);
    // A submodule-less checkout is known by its `.git` folder.
    for name in ["api", "web"] {
        std::fs::create_dir_all(format!("{root}/{name}/.git"))?;
    }
    let mut changes = server.shells.changes(0);
    called(&server, create("c1", "shop", root.clone())).await?;

    // The project, then what was found inside it.
    let mut tracked = Value::Null;
    for _ in 0..2 {
        // Waited out only when nothing is looked for.
        let next = tokio::time::timeout(Duration::from_secs(30), changes.next()).await?;
        let change = next.ok_or_else(|| anyhow!("ended"))?;
        let change = change.map_err(|error| anyhow!("{error}"))?;
        tracked = serde_json::to_value(change.project)?["trackedFolders"].clone();
    }
    let found =
        |name: &str| json!({ "path": format!("{root}/{name}"), "name": name, "discovered": true });
    assert_eq!(tracked, json!([found("api"), found("web")]));
    Ok(())
}
