//! Opening a terminal in a folder that somebody else is about to remove.

#![allow(clippy::unwrap_used, reason = "test helpers")]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use talia_kernel::{Cause, FolderLease, FolderLeases};
use talia_model::ProjectId;
use talia_terminal::{CloseRequest, OpenRequest, TerminalError};
use tokio::sync::{Mutex as Gate, Notify};

use crate::support::{Server, config, terminals_beside};

/// One folder, which one can have at a time.
#[derive(Default)]
struct Folder {
    gate: Arc<Gate<()>>,
    asked: Mutex<Vec<String>>,
    asks: Notify,
}

#[async_trait]
impl FolderLeases for Folder {
    async fn undo(&self, _: &str, _: bool) -> FolderLease {
        unreachable!()
    }
    async fn start_turn(&self, _: &ProjectId, _: Option<&str>) -> Result<FolderLease, Cause> {
        unreachable!()
    }
    async fn open_terminal(&self, folder: &str) -> FolderLease {
        self.asked.lock().unwrap().push(folder.to_owned());
        self.asks.notify_one();
        FolderLease::new(self.gate.clone().lock_owned().await)
    }
}

fn server(folder: &Arc<Folder>) -> anyhow::Result<Server> {
    let home = tempfile::tempdir()?;
    let leases: Arc<dyn FolderLeases> = folder.clone();
    Ok(Server {
        terminals: terminals_beside(config(home.path()), Some(leases)),
        home,
    })
}

/// A request for the folder `inner` of the worktree `tree`.
fn in_worktree(server: &Server) -> anyhow::Result<OpenRequest> {
    let tree = server.home.path().join("tree");
    std::fs::create_dir_all(tree.join("inner"))?;
    Ok(OpenRequest {
        cwd: tree.join("inner").display().to_string(),
        worktree_path: Some(Some(serde_json::from_value(json!(
            tree.display().to_string()
        ))?)),
        ..server.open("t1", "term-1")
    })
}

#[tokio::test]
async fn a_terminal_does_not_open_in_a_worktree_that_is_being_removed() -> anyhow::Result<()> {
    let folder = Arc::new(Folder::default());
    let server = server(&folder)?;
    let request = in_worktree(&server)?;
    let tree = server.home.path().join("tree");

    let removal = folder.gate.lock().await;
    let opening = server.terminals.open(request.clone());
    let (opened, removed) = tokio::join!(opening, async {
        folder.asks.notified().await;
        let removed = std::fs::remove_dir_all(&tree);
        drop(removal);
        removed
    });
    removed?;
    let refused = opened.map(drop).unwrap_err();
    assert!(
        matches!(refused, TerminalError::CwdNotFound { .. }),
        "{refused:?}"
    );
    let asked = folder.asked.lock().unwrap().clone();
    assert_eq!(asked, [tree.display().to_string()]);

    // Once the shell runs the folder is free again. Without a worktree the
    // folder of the shell counts.
    let opened = server.terminals.open(server.open("t1", "term-1")).await?;
    assert!(opened.pid.is_some());
    assert_eq!(folder.asked.lock().unwrap().last(), Some(&server.cwd()));
    assert!(folder.gate.try_lock().is_ok());
    let close = CloseRequest {
        thread_id: "t1".into(),
        ..CloseRequest::default()
    };
    server.terminals.close(close).await?;
    server.terminals.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_server_that_stops_does_not_wait_for_the_folder() -> anyhow::Result<()> {
    let folder = Arc::new(Folder::default());
    let server = server(&folder)?;
    let request = in_worktree(&server)?;
    let _removal = folder.gate.lock().await;
    let (opened, ()) = tokio::join!(server.terminals.open(request), async {
        folder.asks.notified().await;
        server.terminals.shutdown().await;
    });
    assert!(opened.is_err());
    Ok(())
}
