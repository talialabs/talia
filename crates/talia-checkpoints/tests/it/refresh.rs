//! What is read again after a capture.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use talia_app::Want;
use talia_checkpoints::Refreshes;
use talia_kernel::testing::id;
use talia_kernel::{Cause, ProjectFolders, VcsStatusRefresh, cause};
use talia_model::ProjectId;
use tokio::sync::Semaphore;

use crate::races::{SCOPE, server};
use crate::support::Place;

/// Notes a folder when asked, and again when it may answer: with an error.
struct Status {
    seen: Mutex<Vec<String>>,
    may_answer: Semaphore,
}

#[async_trait]
impl VcsStatusRefresh for Status {
    async fn refresh_local_status(&self, cwd: &str) -> Result<(), Cause> {
        self.seen.lock().unwrap().push(format!("asked {cwd}"));
        self.may_answer.acquire().await.unwrap().forget();
        self.seen.lock().unwrap().push(format!("answered {cwd}"));
        Err(cause("git took too long".to_owned()))
    }
}

fn status() -> Arc<Status> {
    Arc::new(Status {
        seen: Mutex::default(),
        may_answer: Semaphore::new(0),
    })
}

async fn until(status: &Status, lines: usize) -> Vec<String> {
    loop {
        let seen = status.seen.lock().unwrap().clone();
        if seen.len() >= lines {
            return seen;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_capture_refreshes_its_folder_and_waits_for_no_answer() {
    let place = Place::with_commit();
    let cwd = place.repo().to_str().unwrap().to_owned();
    let mut server = server(&place);
    let status = status();
    server.refreshes = Refreshes::new(Want::ready(status.clone() as _), Want::absent());
    server.capture("run:1", SCOPE).await.unwrap();
    assert_eq!(until(&status, 1).await, [format!("asked {cwd}")]);

    // The next one starts beside it, also when there is nothing left to capture.
    server.stored.0.lock().unwrap().runs[0].checkpoint_id = Some(id("checkpoint:done"));
    server.capture("run:1", SCOPE).await.unwrap();
    assert_eq!(server.sink.commits().len(), 1);
    until(&status, 2).await;
    status.may_answer.add_permits(2);
    let answered = format!("answered {cwd}");
    assert_eq!(until(&status, 4).await[2..], [answered.clone(), answered]);
}

#[tokio::test]
async fn neither_a_cancelled_capture_nor_a_stopped_server_refreshes() {
    let place = Place::with_commit();
    let mut server = server(&place);
    let status = status();
    server.refreshes = Refreshes::new(Want::ready(status.clone() as _), Want::absent());
    server.cancel.cancel();
    let _ = server.capture("run:1", SCOPE).await;
    server.cancel = tokio_util::sync::CancellationToken::new();
    server.capture("run:1", SCOPE).await.unwrap();
    until(&status, 1).await;
    // Returns although the status never answers.
    server.refreshes.stop().await;
    status.may_answer.add_permits(2);
    tokio::task::yield_now().await;
    assert_eq!(status.seen.lock().unwrap().len(), 1);
}

/// The projects whose repository was asked for.
#[derive(Default)]
struct Projects(Mutex<Vec<ProjectId>>);

#[async_trait]
impl ProjectFolders for Projects {
    async fn workspace_root(&self, _project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(None)
    }

    async fn find_repository(&self, project_id: &ProjectId) {
        self.0.lock().unwrap().push(project_id.clone());
    }
}

/// A turn can add a project's first remote.
#[tokio::test]
async fn a_capture_has_the_projects_repository_looked_up() {
    let place = Place::with_commit();
    let mut server = server(&place);
    let projects = Arc::new(Projects::default());
    server.refreshes = Refreshes::new(Want::absent(), Want::ready(projects.clone() as _));
    server.capture("run:1", SCOPE).await.unwrap();
    while projects.0.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let thread = server.stored.0.lock().unwrap().thread.clone();
    assert_eq!(*projects.0.lock().unwrap(), [thread.project_id]);
    server.refreshes.stop().await;
}
