//! Where the sync meets the server: the stored threads, and the events that
//! ask for a read at once.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::json;
use talia_contracts::OrchestrationV2TurnItemCommandExecution as CommandExecution;
use talia_kernel::{Cause, DispatchOptions, EventFilter, Reactor};
use talia_model::{
    CommandId, EventBody, InternalCommand, RunStatus, StoredEvent, Thread, ThreadId, TurnItem,
};
use talia_rules::{TurnItemFields, WorkStatus};
use talia_settlement::closes_a_pull_request;
use talia_store::{Error, Store};

use super::reactor::{LinkedThreads, Syncer, text_of};
use super::shell;

/// The condition upstream indexes (`getThreadsWithPullRequests`,
/// `ProjectionStore.ts`), which has to be spelled the same for the index to
/// serve it.
const LINKED: &str = "
SELECT payload_json FROM orchestration_v2_projection_threads
WHERE deleted_at IS NULL
  AND archived_at IS NULL
  AND (CASE WHEN json_valid(payload_json) THEN json_type(payload_json, '$.pullRequests[0]') END) IS NOT NULL";

pub(crate) struct StoreThreads(pub(crate) Store);

#[async_trait]
impl LinkedThreads for StoreThreads {
    async fn linked(&self, only: Option<&ThreadId>) -> Vec<Thread> {
        let only = only.map(|id| id.to_string());
        let read = self.0.read(move |conn| -> Result<Vec<String>, Error> {
            let mut sql = LINKED.to_owned();
            if only.is_some() {
                sql.push_str(" AND thread_id = ?1");
            }
            sql.push_str(" ORDER BY updated_at ASC, thread_id ASC");
            let mut statement = conn.prepare_cached(&sql)?;
            let rows = statement.query_map(rusqlite::params_from_iter(&only), |row| row.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        });
        match read.await {
            // A thread this build cannot read is left alone.
            Ok(rows) => rows
                .iter()
                .filter_map(|row| serde_json::from_str(row).ok())
                .collect(),
            // A sync that was under way when the server stopped: nothing is wrong.
            Err(Error::Closed) => {
                tracing::debug!("threads with pull requests not read: the server is stopping");
                Vec::new()
            }
            Err(error) => {
                let error = &error as &dyn std::error::Error;
                tracing::warn!(error, "threads with pull requests could not be read");
                Vec::new()
            }
        }
    }
}

/// Asks the sync for reads as events call for them.
pub(crate) struct Follow(pub(crate) Arc<OnceLock<Arc<Syncer>>>);

#[async_trait]
impl Reactor for Follow {
    fn name(&self) -> &'static str {
        "pull-request-sync"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::WithTurnItems
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        matches!(
            event.event.body,
            EventBody::ThreadPullRequestLinkUpdated(_)
                | EventBody::ThreadPullRequestSynced(_)
                | EventBody::ThreadCreated(_)
                | EventBody::ThreadSettled(_)
                | EventBody::TurnItemUpdated(_)
                | EventBody::RunUpdated(_)
        )
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        if let Some(syncer) = self.0.get() {
            syncer
                .follow(&event.event.thread_id, &event.event.body)
                .await;
        }
        Ok(())
    }
}

impl Syncer {
    /// What one event asks of the sync.
    pub async fn follow(self: &Arc<Self>, id: &ThreadId, body: &EventBody) {
        match body {
            EventBody::ThreadPullRequestLinkUpdated(link) => {
                self.request_unsynced(id, std::slice::from_ref(link.as_ref()))
                    .await;
            }
            EventBody::ThreadCreated(thread) | EventBody::ThreadPullRequestSynced(thread) => {
                if let Some(Some(links)) = &thread.pull_requests {
                    self.request_unsynced(id, links).await;
                }
            }
            // The sweep leaves settled threads alone, so this is their last read.
            EventBody::ThreadSettled(_) => self.refresh_unmerged(id).await,
            EventBody::TurnItemUpdated(item) => {
                let TurnItem::CommandExecution(command) = item.as_ref() else {
                    return;
                };
                let ended = !item.status().is_work_active();
                if ended {
                    self.link_created(id, command).await;
                    self.reopen_checks(id, command).await;
                }
                // While the agent still answers, so that the thread can settle
                // before its run ends.
                if closes_a_pull_request(&command.input)
                    && self.closes(id, item.id().as_str(), ended)
                {
                    self.refresh_unmerged(id).await;
                }
            }
            EventBody::RunUpdated(run) => {
                let ended = matches!(
                    run.status,
                    RunStatus::Completed
                        | RunStatus::Interrupted
                        | RunStatus::Failed
                        | RunStatus::Cancelled
                        | RunStatus::RolledBack
                );
                if ended && self.run_ended(id) {
                    self.refresh_unmerged(id).await;
                }
            }
            _ => {}
        }
    }

    /// An agent that opens a pull request from a shell gets it linked as
    /// `link_pull_request` would.
    async fn link_created(&self, id: &ThreadId, command: &CommandExecution) {
        let output = command.output.iter().flatten().next();
        let output = output.map_or("", String::as_str);
        for (key, url) in shell::created(&command.input, output) {
            let link = json!({
                "type": "thread.pull-request.link",
                // One per command, so that its end told twice does not link
                // again what the user unlinked.
                "commandId": format!(
                    "server:pr-created-link:{id}:{}:{}",
                    command.id,
                    text_of(&key)
                ),
                "threadId": id,
                "host": key.host,
                "repository": key.repository,
                "number": key.number,
                "url": url,
                "source": "created",
            });
            if let Err(error) = self.dispatch(link).await {
                tracing::warn!(%id, error, "linking a pull request a command created failed");
            }
        }
    }

    /// A push can start new checks: the thread's watches forget what they knew
    /// of the old ones and hold the thread until the pull request was read
    /// again. The run still goes on, so the thread does not show as done
    /// between.
    async fn reopen_checks(&self, id: &ThreadId, command: &CommandExecution) {
        if !shell::pushes(&command.input) {
            return;
        }
        let watched = |thread: &Thread| {
            let mut links = thread.pull_requests.iter().flatten().flatten();
            links.any(|link| matches!(link.watch, Some(Some(_))))
        };
        if !self.threads.linked(Some(id)).await.iter().any(watched) {
            return;
        }
        let told = format!("server:pr-push-checks:{id}:{}", command.id);
        let Ok(command_id) = CommandId::new(told) else {
            return;
        };
        let reopen = InternalCommand::ThreadPullRequestWatchChecksReopen {
            command_id,
            thread_id: id.clone(),
            after_push: true,
        };
        let options = DispatchOptions::default();
        if let Err(error) = self.dispatcher.dispatch(reopen.into(), options).await {
            let error = &error as &dyn std::error::Error;
            tracing::warn!(%id, error, "reopening a watch's checks after a push failed");
        }
    }
}
