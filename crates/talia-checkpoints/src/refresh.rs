//! What clients see of a folder, read again after a capture: its git status,
//! and the repository of a project that had none (`RunFinalizationService.ts`).

use std::sync::Arc;

use talia_app::Want;
use talia_kernel::{ProjectFolders, VcsStatusRefresh};
use talia_model::ProjectId;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// The refreshes that run. The thread's next turn does not wait for them: they
/// change only what is shown. Clones share them.
#[derive(Clone)]
pub struct Refreshes {
    status: Want<dyn VcsStatusRefresh>,
    projects: Want<dyn ProjectFolders>,
    running: TaskTracker,
    stop: CancellationToken,
}

impl Refreshes {
    pub fn new(status: Want<dyn VcsStatusRefresh>, projects: Want<dyn ProjectFolders>) -> Self {
        Self {
            status,
            projects,
            running: TaskTracker::new(),
            stop: CancellationToken::new(),
        }
    }

    pub(crate) fn wanted(&self) -> bool {
        self.status.get().is_some() || self.projects.get().is_some()
    }

    /// A turn can add the first remote (`git remote add`, `gh repo create`).
    pub(crate) fn find_repository(&self, project_id: ProjectId) {
        let Some(projects) = self.projects.get().map(Arc::clone) else {
            return;
        };
        let stop = self.stop.clone();
        self.running.spawn(async move {
            stop.run_until_cancelled(projects.find_repository(&project_id))
                .await;
        });
    }

    /// Never takes the place of one that runs: with turns back to back, none
    /// would come to publish anything.
    pub(crate) fn start(&self, cwd: String) {
        let Some(status) = self.status.get().map(Arc::clone) else {
            return;
        };
        let stop = self.stop.clone();
        self.running.spawn(async move {
            let done = stop.run_until_cancelled(status.refresh_local_status(&cwd));
            if let Some(Err(error)) = done.await {
                tracing::warn!(
                    cwd,
                    error = &*error as &dyn std::error::Error,
                    "failed to refresh the git status after a checkpoint"
                );
            }
        });
    }

    /// Ends those that run.
    pub async fn stop(&self) {
        self.stop.cancel();
        self.running.close();
        self.running.wait().await;
    }
}
