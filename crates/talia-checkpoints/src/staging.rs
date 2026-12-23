//! Goes on staging a folder that git could not stage within a capture's 30 seconds
//! (`CheckpointService.prepareObjects`). Only the objects stay, so that a later
//! capture is done in time.
//!
//! It holds neither the folder's lock nor its lease, and no lock of git's: it has an
//! index of its own. So turns, undos and the person's git go on meanwhile.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_git::SlowStaging;
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::service::Checkpoints;

/// Two at once leave git free for what people wait for.
const AT_ONCE: usize = 2;
/// Also bounds what comes before and after the five minutes of `git add`.
const LIMIT: Duration = Duration::from_secs(6 * 60);

pub(crate) struct Preparations {
    /// By folder: at most one in each.
    running: Mutex<HashMap<String, CancellationToken>>,
    ended: Notify,
    writers: Arc<Semaphore>,
    /// Ends all of them, with the server.
    stop: CancellationToken,
}

impl Default for Preparations {
    fn default() -> Self {
        Self {
            running: Mutex::default(),
            ended: Notify::new(),
            writers: Arc::new(Semaphore::new(AT_ONCE)),
            stop: CancellationToken::new(),
        }
    }
}

impl Preparations {
    fn running(&self) -> MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn runs_in(&self, cwd: &str) -> bool {
        self.running().contains_key(cwd)
    }

    /// Ends those in folders for which `concerns` holds. Returns when git has ended.
    async fn end(&self, concerns: impl Fn(&Path) -> bool) {
        loop {
            let mut ended = pin!(self.ended.notified());
            ended.as_mut().enable();
            let is_none = {
                let running = self.running();
                let left = running.iter().filter(|(cwd, _)| concerns(Path::new(cwd)));
                left.inspect(|(_, stop)| stop.cancel()).count() == 0
            };
            if is_none {
                return;
            }
            ended.await;
        }
    }

    pub(crate) async fn end_all(&self) {
        self.stop.cancel();
        self.end(|_| true).await;
    }

    /// Ends those in `folder` and below it, before it is removed.
    pub(crate) async fn end_in(&self, folder: &Path) {
        let real = |path: &Path| -> PathBuf {
            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
        };
        let folder = real(folder);
        self.end(|cwd| real(cwd).starts_with(&folder)).await;
    }
}

/// Its entry in [`Preparations::running`].
struct Running {
    of: Checkpoints,
    cwd: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        let preparations = self.of.preparations();
        preparations.running().remove(&self.cwd);
        preparations.ended.notify_waiters();
    }
}

impl Checkpoints {
    /// Ends what goes on in the background. Nothing starts there any more.
    pub async fn stop(&self) {
        self.preparations().end_all().await;
    }

    /// Once per folder until a capture succeeds there: if the minutes did not do
    /// either, or hashing alone takes too long, the same again writes only the same.
    pub(crate) fn prepare_objects(&self, cwd: &str, slow: SlowStaging) {
        let preparations = self.preparations();
        // A later turn can try again.
        let Ok(writer) = Arc::clone(&preparations.writers).try_acquire_owned() else {
            return;
        };
        let stop = preparations.stop.child_token();
        {
            let mut running = preparations.running();
            if stop.is_cancelled() || running.contains_key(cwd) || !self.may_prepare(cwd) {
                return;
            }
            running.insert(cwd.to_owned(), stop.clone());
        }
        let running = Running {
            of: self.clone(),
            cwd: cwd.to_owned(),
        };
        tokio::spawn(async move {
            running.of.stage_on(&running.cwd, &slow, stop).await;
            drop(writer);
            drop(running);
        });
    }

    async fn stage_on(&self, cwd: &str, slow: &SlowStaging, stop: CancellationToken) {
        tracing::info!(
            cwd,
            "git could not stage this folder in time and goes on in the background"
        );
        let limited = stop.child_token();
        let git = self.git().with_cancel(limited.clone());
        let mut prepared = pin!(git.prepare_objects(slow));
        let done = tokio::select! {
            biased;
            done = prepared.as_mut() => done,
            () = self.clock().sleep(LIMIT) => {
                limited.cancel();
                prepared.await
            }
        };
        match done {
            Ok(()) => self.is_prepared(cwd),
            Err(_) if stop.is_cancelled() => self.was_not_prepared(cwd),
            Err(error) => tracing::warn!(
                cwd,
                error = &error as &dyn std::error::Error,
                "a folder is too slow for checkpoints, also in the background"
            ),
        }
    }
}
