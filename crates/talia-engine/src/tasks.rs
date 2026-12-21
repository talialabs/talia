//! The engine's own background work, and its end.

use std::sync::OnceLock;
use std::time::Duration;

use talia_prims::{Clock, timeout};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Longer than an attempt that was cancelled may take to clean up.
const STOP_LIMIT: Duration = Duration::from_secs(10);

/// The commands that run, the workers with their attempts, and the reactors.
#[derive(Default)]
pub struct Tasks {
    /// For workers and reactors, set when they start. A command that has begun
    /// is let through.
    stop: OnceLock<CancellationToken>,
    running: TaskTracker,
}

impl Tasks {
    /// The token that ends them: with the server's, or before it by [`Self::stop`].
    pub fn start(&self, server: &CancellationToken) -> CancellationToken {
        self.stop.get_or_init(|| server.child_token()).clone()
    }

    pub fn spawn<F>(&self, work: F) -> JoinHandle<F::Output>
    where
        F: Future<Output: Send> + Send + 'static,
    {
        self.running.spawn(work)
    }

    pub async fn stop(&self, clock: &dyn Clock) {
        if let Some(stop) = self.stop.get() {
            stop.cancel();
        }
        self.running.close();
        if timeout(clock, STOP_LIMIT, self.running.wait())
            .await
            .is_none()
        {
            let left = self.running.len();
            tracing::warn!(left, "background work did not end in time");
        }
    }
}
