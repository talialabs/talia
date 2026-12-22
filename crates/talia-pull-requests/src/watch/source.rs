//! Where the watcher meets the server: GitHub, the stored threads and the
//! events that ask for a read at once.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use talia_kernel::{Cause, EventFilter, Reactor};
use talia_model::{EventBody, RunStatus, StoredEvent, Thread, ThreadId};
use talia_store::{Error, Store};

use super::watcher::{WatchedThreads, Watcher};

/// The condition upstream indexes (`PULL_REQUEST_WATCH_CANDIDATE_CONDITION`),
/// which has to be spelled the same for the index to serve it.
const WATCHED: &str = "
SELECT payload_json FROM orchestration_v2_projection_threads
WHERE deleted_at IS NULL AND archived_at IS NULL
  AND (instr(payload_json, '\"watch\"') > 0 OR instr(payload_json, char(92) || 'u00') > 0)";

pub(crate) struct StoreThreads(pub(crate) Store);

#[async_trait]
impl WatchedThreads for StoreThreads {
    async fn watched(&self, only: Option<&ThreadId>) -> Vec<Thread> {
        let only = only.map(|id| id.to_string());
        let read = self.0.read(move |conn| -> Result<Vec<String>, Error> {
            let mut sql = WATCHED.to_owned();
            if only.is_some() {
                sql.push_str(" AND thread_id = ?1");
            }
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map(rusqlite::params_from_iter(&only), |row| row.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        });
        match read.await {
            // A thread this build cannot read is left alone.
            Ok(rows) => rows
                .iter()
                .filter_map(|row| serde_json::from_str(row).ok())
                .collect(),
            Err(error) => {
                let error = &error as &dyn std::error::Error;
                tracing::warn!(error, "watched threads could not be read");
                Vec::new()
            }
        }
    }
}

/// Asks the watcher for reads as events call for them. The reads go on their
/// own task: the events of a thread must not wait for GitHub.
pub(crate) struct Follow(pub(crate) Arc<std::sync::OnceLock<Arc<Watcher>>>);

#[async_trait]
impl Reactor for Follow {
    fn name(&self) -> &'static str {
        "pull-request-watch"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::WithTurnItems
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        matches!(
            event.event.body,
            EventBody::ThreadPullRequestSynced(_)
                | EventBody::TurnItemUpdated(_)
                | EventBody::RunUpdated(_)
        )
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let Some(watcher) = self.0.get() else {
            return Ok(());
        };
        let watcher = Arc::clone(watcher);
        match &event.event.body {
            EventBody::ThreadPullRequestSynced(thread) => {
                let thread = thread.as_ref().clone();
                tokio::spawn(async move { watcher.read_new(&thread).await });
            }
            EventBody::TurnItemUpdated(item) => {
                // In order: a later update of the same item replaces this one.
                let value = json!(item);
                let finished = matches!(
                    value["status"].as_str(),
                    Some("completed" | "failed" | "cancelled" | "interrupted")
                );
                let item = item.as_ref().clone();
                if finished {
                    tokio::spawn(async move { watcher.item(&item).await });
                } else {
                    watcher.item(&item).await;
                }
            }
            EventBody::RunUpdated(run) => {
                if matches!(
                    run.status,
                    RunStatus::Completed
                        | RunStatus::Interrupted
                        | RunStatus::Failed
                        | RunStatus::Cancelled
                ) {
                    watcher.run_ended(&run.thread_id);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
