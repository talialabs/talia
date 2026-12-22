//! Looking into project folders for repositories: one at a time.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, ensure};
use futures_util::StreamExt as _;
use serde_json::{Value, json};

use crate::fixture::Server;

/// Far longer than a look takes: waited out only when it never comes.
const PATIENCE: Duration = Duration::from_secs(30);

/// A project folder whose `t3.json` is a pipe: a look into it waits there
/// until the test lets it go.
struct Held {
    folder: String,
    pipe: PathBuf,
}

impl Held {
    fn new(server: &Server, name: &str) -> Result<Self> {
        let folder = format!("{}/{name}", server.root);
        std::fs::create_dir_all(&folder)?;
        let pipe = PathBuf::from(&folder).join("t3.json");
        ensure!(Command::new("mkfifo").arg(&pipe).status()?.success());
        Ok(Self { folder, pipe })
    }

    /// Lets the one that waits go on.
    async fn release(&self) -> Result<()> {
        let pipe = self.pipe.clone();
        tokio::task::spawn_blocking(move || std::fs::write(pipe, "{}")).await??;
        Ok(())
    }
}

impl Drop for Held {
    /// A look that still waits would keep the test from ending.
    fn drop(&mut self) {
        let pipe = self.pipe.clone();
        // Never creates the file, so that it ends once the folder is gone.
        std::thread::spawn(move || {
            while std::fs::OpenOptions::new()
                .write(true)
                .open(&pipe)
                .and_then(|mut file| file.write_all(b"{}"))
                .is_ok()
            {}
        });
    }
}

async fn create(server: &Server, project: &str, root: &str) -> Result<()> {
    let payload = json!({
        "type": "project.create",
        "commandId": format!("create:{project}"),
        "projectId": project,
        "title": project,
        "workspaceRoot": root,
    });
    let made = server.mutate(payload).await;
    made.map_err(|error| anyhow!("{error}")).map(drop)
}

async fn tracked(server: &Server, project: &str) -> Result<Value> {
    let projects = server.projects.active().await?;
    let all = serde_json::to_value(projects)?;
    let found = all.as_array().into_iter().flatten();
    let mut found = found.filter(|it| it["id"] == project);
    Ok(found.next().context("no such project")?["trackedFolders"].clone())
}

/// Returns once the project tracks something.
async fn found(server: &Server, project: &str) -> Result<Value> {
    let mut changes = server.shells.changes(0);
    loop {
        let change = tokio::time::timeout(PATIENCE, changes.next()).await;
        let change = change.with_context(|| format!("{project} tracks nothing"))?;
        let change = change
            .context("ended")?
            .map_err(|error| anyhow!("{error}"))?;
        let shell = serde_json::to_value(change.project)?;
        let folders = &shell["trackedFolders"];
        if shell["id"] == project && folders.as_array().is_some_and(|it| !it.is_empty()) {
            return Ok(folders.clone());
        }
    }
}

/// A folder with one repository inside.
fn shop(folder: &str) -> Result<Value> {
    std::fs::create_dir_all(format!("{folder}/api/.git"))?;
    Ok(json!([{ "path": format!("{folder}/api"), "name": "api", "discovered": true }]))
}

/// Lets looks that do not wait come to their end. Too short a while lets a
/// broken server pass; it never fails a good one.
async fn a_while(server: &Server) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        tracked(server, "slow").await?;
    }
    Ok(())
}

#[tokio::test]
async fn one_project_folder_is_looked_through_at_a_time() -> Result<()> {
    let server = Server::new("a", false).await?;
    let slow = Held::new(&server, "slow")?;
    let root = format!("{}/shop", server.root);
    let api = shop(&root)?;
    create(&server, "slow", &slow.folder).await?;
    // The interval passes while the look still waits: the folder is read
    // again, and is not looked through a second time beside or after it.
    server.clock.advance(Duration::from_secs(31)).await;
    server.projects.active().await?;
    create(&server, "shop", &root).await?;
    a_while(&server).await?;
    assert_eq!(tracked(&server, "shop").await?, json!([]));

    slow.release().await?;
    assert_eq!(found(&server, "shop").await?, api);
    Ok(())
}

#[tokio::test]
async fn what_a_look_found_is_stored_without_another_one() -> Result<()> {
    let server = Server::new("a", false).await?;
    let slow = Held::new(&server, "slow")?;
    let api = shop(&slow.folder)?;
    create(&server, "slow", &slow.folder).await?;
    slow.release().await?;
    // A second look would wait at the pipe.
    assert_eq!(found(&server, "slow").await?, api);
    Ok(())
}
