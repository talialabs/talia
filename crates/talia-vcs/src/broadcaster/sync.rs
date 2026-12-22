//! The branch a thread is recorded on follows the one checked out in its
//! worktree (`orchestration-v2/WorktreeBranchSync.ts`): an agent, or somebody
//! in a terminal, makes or switches a branch, and every thread of that worktree
//! is told.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures_util::StreamExt as _;
use serde_json::json;
use talia_kernel::{Cause, DispatchOptions, Dispatcher, cause};
use talia_model::{ClientCommand, Command};
use talia_store::rusqlite::{self, Row};
use talia_store::{FromRow, Query, Store};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::{BranchChange, real_folder};
use crate::feature::{Services, Shared};
use crate::locks::Locks;

/// Folders resolved at a time.
const CONCURRENCY: usize = 16;

/// A thread with a worktree, in the order the client lists them.
struct Thread {
    id: String,
    worktree: String,
    branch: Option<String>,
}

impl FromRow for Thread {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            worktree: row.get(1)?,
            branch: row.get(2)?,
        })
    }
}

/// Every update stamps `updatedAt`, so this order keeps the order by recency.
const THREADS: &str = "\
SELECT t.thread_id,
       json_extract(t.payload_json, '$.worktreePath'),
       json_extract(t.payload_json, '$.branch')
FROM orchestration_v2_projection_threads t
WHERE t.deleted_at IS NULL
  AND json_extract(t.payload_json, '$.worktreePath') IS NOT NULL
ORDER BY t.archived_at IS NOT NULL, t.updated_at, t.thread_id";

async fn threads(store: &Store) -> talia_store::Result<Vec<Thread>> {
    store.read(|conn| conn.all(THREADS, [])).await
}

impl Services {
    /// Records `branch`, which `cwd` (a real path) was found on, on the threads
    /// of that worktree that say otherwise.
    pub(crate) async fn follow_branch(
        &self,
        dispatcher: &dyn Dispatcher,
        cwd: &str,
        branch: &str,
    ) -> Result<(), Cause> {
        let rows = threads(&self.store).await.map_err(cause)?;
        let paths: HashSet<String> = rows.iter().map(|row| row.worktree.clone()).collect();
        // A thread may name its worktree through a symbolic link.
        let matching: HashSet<String> = futures_util::stream::iter(paths)
            .map(|path| async move {
                let same = path == cwd || real_folder(&path).await == cwd;
                same.then_some(path)
            })
            .buffer_unordered(CONCURRENCY)
            .filter_map(std::future::ready)
            .collect()
            .await;
        let behind: Vec<&Thread> = rows
            .iter()
            .filter(|row| matching.contains(&row.worktree))
            .filter(|row| row.branch.as_deref() != Some(branch))
            .collect();
        if behind.is_empty() {
            return Ok(());
        }
        // The change may have waited behind a generated name or another
        // checkout.
        let current = self.workflow.current_branch(cwd).await.map_err(cause)?;
        if current.as_deref() != Some(branch) {
            return Ok(());
        }
        for thread in behind {
            let command = json!({
                "type": "thread.metadata.update",
                "commandId": self.env.uuids.v4(),
                "threadId": thread.id,
                "branch": branch,
                "expectedBranch": thread.branch,
                "expectedWorktreePath": thread.worktree,
            });
            let rejected = match serde_json::from_value::<ClientCommand>(command) {
                Ok(command) => dispatcher
                    .dispatch(Command::from(command), DispatchOptions::default())
                    .await
                    .err()
                    .map(|error| error.to_string()),
                Err(error) => Some(error.to_string()),
            };
            if let Some(error) = rejected {
                tracing::warn!(
                    thread_id = thread.id,
                    error,
                    "worktree branch update was rejected"
                );
            }
        }
        Ok(())
    }
}

impl Services {
    /// Reads which branch a worktree is on and records it, for a worktree that
    /// nothing watches.
    pub(crate) async fn follow_checked_out(&self, worktree: &str) {
        let Some(dispatcher) = self.dispatcher.get() else {
            return;
        };
        let cwd = real_folder(worktree).await;
        let followed = match self.workflow.current_branch(&cwd).await {
            Ok(Some(branch)) => self.follow_branch(dispatcher.as_ref(), &cwd, &branch).await,
            Ok(None) => Ok(()),
            Err(error) => Err(cause(error)),
        };
        if let Err(error) = followed {
            tracing::warn!(cwd, %error, "failed to record the worktree's branch");
        }
    }
}

/// Follows the branches until the server stops. Different worktrees do not wait
/// for each other: a busy thread delays only its own.
pub(crate) async fn follow_branches(shared: Shared, stop: CancellationToken) {
    let services = shared.get();
    let Some(mut changes) = services.broadcaster.branch_changes() else {
        return;
    };
    let tasks = TaskTracker::new();
    let worktrees = Arc::new(Locks::default());
    // The one change of a folder that waits for the worktree's turn.
    let waiting: Arc<std::sync::Mutex<HashMap<String, String>>> = Arc::default();
    loop {
        let change = tokio::select! {
            () = stop.cancelled() => break,
            change = changes.recv() => change,
        };
        let Some(BranchChange {
            cwd,
            ref_name: Some(branch),
        }) = change
        else {
            if change.is_none() {
                break;
            }
            continue;
        };
        let queued = waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(cwd.clone(), branch);
        if queued.is_some() {
            continue;
        }
        let (shared, worktrees, waiting) =
            (shared.clone(), Arc::clone(&worktrees), Arc::clone(&waiting));
        let stop = stop.clone();
        tasks.spawn(async move {
            let follow = async {
                let _turn = worktrees.lock(&cwd).await;
                let branch = waiting
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&cwd);
                let services = shared.get();
                let (Some(branch), Some(dispatcher)) = (branch, services.dispatcher.get()) else {
                    return;
                };
                let followed = services
                    .follow_branch(dispatcher.as_ref(), &cwd, &branch)
                    .await;
                if let Err(error) = followed {
                    tracing::warn!(cwd, %error, "failed to record the worktree's branch");
                }
            };
            stop.run_until_cancelled(follow).await;
        });
    }
    tasks.close();
    tasks.wait().await;
}
