//! The git status clients see, read again after a capture
//! (`RunFinalizationService.ts`).

use std::sync::Arc;

use talia_app::Want;
use talia_kernel::VcsStatusRefresh;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// The refreshes that run. The thread's next turn does not wait for them: they
/// change only what is shown. Clones share them.
#[derive(Clone)]
pub struct Refreshes {
    status: Want<dyn VcsStatusRefresh>,
    running: TaskTracker,
    stop: CancellationToken,
}

impl Refreshes {
    pub fn new(status: Want<dyn VcsStatusRefresh>) -> Self {
        Self {
            status,
            running: TaskTracker::new(),
            stop: CancellationToken::new(),
        }
    }

    pub(crate) fn wanted(&self) -> bool {
        self.status.get().is_some()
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
