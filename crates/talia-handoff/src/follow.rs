//! Takes moves on without a user: when the turn one waits for ends, when its
//! thread is unarchived, once after a start for those a restart cut short, and
//! every half minute for those whose outcome is not known.

use std::time::Duration;

use async_trait::async_trait;
use talia_kernel::{Cause, Reactor, cause};
use talia_model::{EventBody, RunStatus, StoredEvent, ThreadId};
use tokio_util::sync::CancellationToken;

use crate::service::{Moves, locked};

const RETRY: Duration = Duration::from_secs(30);

pub(crate) struct Follow(pub Moves);

#[async_trait]
impl Reactor for Follow {
    fn name(&self) -> &'static str {
        "thread-handoff"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            EventBody::RunUpdated(run) => matches!(
                run.status,
                RunStatus::Completed
                    | RunStatus::Failed
                    | RunStatus::Cancelled
                    | RunStatus::Interrupted
                    | RunStatus::RolledBack
            ),
            EventBody::ThreadUnarchived(_) => true,
            _ => false,
        }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        self.0.settle_later(event.event.thread_id.clone());
        Ok(())
    }
}

impl Moves {
    /// Each thread settles on its own: one stalled move must not hold up the
    /// others.
    pub fn settle_later(&self, thread_id: ThreadId) {
        let moves = self.clone();
        self.tasks
            .spawn(async move { moves.settle(&thread_id).await });
    }

    /// The threads with a move that waits or was cut short.
    async fn unfinished(&self) -> Result<Vec<ThreadId>, Cause> {
        let ids: Vec<String> = self
            .services
            .store
            .get()
            .read(|conn| {
                let mut statement = conn.prepare(
                    "SELECT thread_id FROM orchestration_v2_projection_threads
                     WHERE deleted_at IS NULL AND archived_at IS NULL
                       AND json_extract(payload_json, '$.handoff.state') IN ('pending', 'departing')
                     ORDER BY updated_at, thread_id",
                )?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                Ok::<_, talia_store::Error>(rows.collect::<Result<_, _>>()?)
            })
            .await
            .map_err(|error| cause(error.to_string()))?;
        Ok(ids
            .into_iter()
            .filter_map(|id| ThreadId::new(id).ok())
            .collect())
    }

    pub async fn follow(self, stop: CancellationToken) {
        match self.unfinished().await {
            Ok(threads) => threads.into_iter().for_each(|id| self.settle_later(id)),
            Err(error) => tracing::warn!(%error, "unfinished moves were not looked for"),
        }
        let mut tick = tokio::time::interval(RETRY);
        // The first tick is at once, and the sweep just ran.
        tick.tick().await;
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                _ = tick.tick() => {}
            }
            let unsure: Vec<ThreadId> = locked(&self.recovering).keys().cloned().collect();
            unsure.into_iter().for_each(|id| self.settle_later(id));
        }
    }
}
