//! What became of the turn a run's prompt started (`recordRunOutcome`). A
//! dispatch is recorded once accepted; the turn can still fail, so it is
//! followed, and followed again after a restart.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_kernel::{EventFilter, EventStream, ReadError, RecordFilter, SinkError, Subscription};
use talia_model::{EventBody, MessageId, RecordField, Run, RunId, RunStatus, ThreadId, TurnItem};
use talia_store::rusqlite::Connection;

use crate::service::Schedules;
use crate::sql::Followed;

/// Each wait is bounded, so a message can wait in the queue or in a turn for
/// any length of time.
const WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a follow-up to an unread steer may take after its turn settled.
const UNREAD_WAIT: Duration = Duration::from_secs(30);

/// The run whose prompt is followed.
#[derive(Debug, Clone)]
struct Watch {
    task_id: String,
    started: String,
    thread_id: ThreadId,
    message_id: MessageId,
}

#[derive(Debug, thiserror::Error)]
enum Lost {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Events(#[from] SinkError),
    #[error("the thread's events ended")]
    Ended,
}

fn terminal(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Interrupted
            | RunStatus::Cancelled
            | RunStatus::RolledBack
    )
}

/// What a run that did not complete says.
fn unsuccessful(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Interrupted => "The run was stopped.",
        RunStatus::Cancelled => "The run was cancelled.",
        RunStatus::RolledBack => "The run was rolled back.",
        RunStatus::Completed => "The turn ended without reading this prompt.",
        _ => "The run failed.",
    }
}

impl Schedules {
    /// Follows the prompt's turn, in place of what followed the task before.
    pub(crate) fn watch_outcome(
        &self,
        task_id: &str,
        started: &str,
        thread_id: &ThreadId,
        message_id: &str,
    ) {
        let Ok(message_id) = MessageId::new(message_id) else {
            return;
        };
        let watch = Watch {
            task_id: task_id.to_owned(),
            started: started.to_owned(),
            thread_id: thread_id.clone(),
            message_id,
        };
        let this = self.clone();
        self.follow(task_id, async move {
            if let Err(error) = this.record_outcome(&watch).await {
                tracing::warn!(
                    task_id = %watch.task_id,
                    %error,
                    "could not record a scheduled run outcome"
                );
            }
        });
    }

    /// A statement against the row, while it is still this run's.
    async fn on_row<T: Send + 'static>(
        &self,
        watch: &Watch,
        work: impl FnOnce(&Followed<'_>, &Connection) -> talia_store::Result<T> + Send + 'static,
    ) -> Result<T, talia_store::Error> {
        let watch = watch.clone();
        let message_id = watch.message_id.to_string();
        self.ports()
            .store
            .get()
            .write(move |tx| {
                let followed = Followed {
                    id: &watch.task_id,
                    started: &watch.started,
                    message_id: &message_id,
                };
                work(&followed, tx)
            })
            .await
    }

    async fn finished(&self, watch: &Watch) -> Result<(), Lost> {
        if self.on_row(watch, |row, conn| row.finish(conn)).await? {
            self.notify();
        }
        Ok(())
    }

    /// The events of the thread from now on.
    async fn events(&self, thread_id: &ThreadId) -> Result<EventStream, SinkError> {
        let sink = self.ports().sink.get();
        let after_sequence = sink.latest_sequence(Some(thread_id)).await?;
        Ok(sink.subscribe(Subscription {
            thread_id: Some(thread_id.clone()),
            after_sequence,
            through_sequence: None,
            kind: None,
            filter: EventFilter::All,
            bounded: false,
        }))
    }

    async fn record_outcome(&self, watch: &Watch) -> Result<(), Lost> {
        let Watch {
            thread_id,
            message_id,
            ..
        } = watch;
        let reads = self.ports().reads.get();
        if reads.find_thread(thread_id).await?.is_none() {
            return self.finished(watch).await;
        }
        loop {
            // A newer run of the task replaces this watch; a deleted task ends it.
            if !self.on_row(watch, |row, conn| row.current(conn)).await? {
                return Ok(());
            }
            // Listens before reading, so that nothing falls between.
            let mut events = self.events(thread_id).await?;
            let Some(run_id) = self.run_of_message(thread_id, message_id).await? else {
                if self
                    .on_row(watch, |row, conn| row.mark_queued(conn, false))
                    .await?
                {
                    self.notify();
                }
                return self.finished(watch).await;
            };
            let Some(current) = self.run(thread_id, &run_id).await? else {
                return self.finished(watch).await;
            };
            let queued = current.status == RunStatus::Queued;
            // A run that already ended is recorded below in one write, so it
            // never reads as succeeded with Queued cleared in between.
            if !terminal(current.status) {
                let changed = self
                    .on_row(watch, move |row, conn| {
                        let changed = row.mark_queued(conn, queued)?;
                        let cleared = !queued && row.clear_held(conn)?;
                        Ok(changed || cleared)
                    })
                    .await?;
                if changed {
                    self.notify();
                }
            }
            let Some(run) = self.settle(watch, &mut events, &run_id, queued).await? else {
                continue;
            };
            if queued || !terminal(run.status) {
                continue;
            }
            if self.run_of_message(thread_id, message_id).await?.as_ref() != Some(&run_id) {
                continue;
            }
            // A message steered into another run's turn is settled only once
            // its delivery is.
            let mut undelivered = false;
            if &current.user_message_id != message_id {
                match self.steer_unread(watch, &run_id, &run.id).await? {
                    Steer::Read => {}
                    Steer::Moved => continue,
                    Steer::Unread => undelivered = true,
                }
            }
            if run.status == RunStatus::Completed && !undelivered {
                let changed = self
                    .on_row(watch, |row, conn| {
                        let cleared = row.clear_held(conn)?;
                        let unqueued = row.mark_queued(conn, false)?;
                        let removed = row.remove_spent(conn)?;
                        Ok(cleared || unqueued || removed)
                    })
                    .await?;
                if changed {
                    self.notify();
                }
                return self.finished(watch).await;
            }
            // A cancelled queued run never delivered its message, so it fails
            // like any other end.
            let error = self.failure(thread_id, &run).await?;
            let changed = self
                .on_row(watch, move |row, conn| {
                    Ok(row.fail(conn, &error)? || row.mark_queued(conn, false)?)
                })
                .await?;
            if changed {
                self.notify();
            }
            return self.finished(watch).await;
        }
    }

    /// Waits until the run ends, or leaves the queue when it was in it. `None`
    /// when the message moved to another run meanwhile, or nothing happened for
    /// long.
    async fn settle(
        &self,
        watch: &Watch,
        events: &mut EventStream,
        run_id: &RunId,
        queued: bool,
    ) -> Result<Option<Run>, Lost> {
        let thread_id = &watch.thread_id;
        let clock = Arc::clone(&self.ports().env.get().clock);
        loop {
            // A declined steer, or one the turn ended without reading, requeues
            // the message as its own run; Send now moves it into the running
            // turn.
            let now = self.run_of_message(thread_id, &watch.message_id).await?;
            if now.as_ref() != Some(run_id) {
                return Ok(None);
            }
            let Some(run) = self.run(thread_id, run_id).await? else {
                return Ok(None);
            };
            if terminal(run.status) || (queued && run.status != RunStatus::Queued) {
                return Ok(Some(run));
            }
            let next = async {
                loop {
                    let stored = events.next().await.ok_or(Lost::Ended)??;
                    if matches!(
                        stored.event.body,
                        EventBody::RunCreated(_)
                            | EventBody::RunUpdated(_)
                            | EventBody::MessageUpdated(_)
                    ) {
                        return Ok::<_, Lost>(());
                    }
                }
            };
            tokio::select! {
                next = next => next?,
                () = clock.sleep(WAIT) => return Ok(None),
            }
        }
    }

    /// Whether the turn a prompt was steered into ended without reading it.
    async fn steer_unread(
        &self,
        watch: &Watch,
        sent_to: &RunId,
        ran_in: &RunId,
    ) -> Result<Steer, Lost> {
        let Watch {
            thread_id,
            message_id,
            ..
        } = watch;
        if let Some(outbox) = self.ports().outbox.get() {
            let mut effects = self.unsettled_steers(thread_id, message_id).await?;
            effects.push(format!("effect:checkpoint.capture:{}", sent_to.as_str()));
            for effect in effects {
                outbox.wait_settled(&effect).await?;
            }
        }
        let mut events = self.events(thread_id).await?;
        // The steer's item stays on the run it was sent to, even after a
        // restart continues it.
        let filter = RecordFilter {
            turn_item_run_ids: Some(vec![Some(sent_to.clone()), Some(ran_in.clone())]),
            turn_item_types: Some(vec!["user_message"]),
            turn_item_statuses: Some(vec!["pending"]),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread_id, &[RecordField::TurnItems], filter)
            .await?;
        // Checked after the read: a requeue that lands during it has already
        // moved the message.
        if self.run_of_message(thread_id, message_id).await?.as_ref() != Some(sent_to) {
            return Ok(Steer::Moved);
        }
        let unread = records.turn_items.iter().any(|item| {
            matches!(item, TurnItem::UserMessage(item)
                if &item.message_id == message_id && item.status == ItemStatus::Pending)
        });
        if !unread {
            return Ok(Steer::Read);
        }
        // The delivery and checkpoint have settled. Allow the end of the run to
        // commit a follow-up without watching an orphaned item forever.
        let clock = Arc::clone(&self.ports().env.get().clock);
        let next = async {
            loop {
                let stored = events.next().await.ok_or(Lost::Ended)??;
                match &stored.event.body {
                    EventBody::TurnItemUpdated(item) => {
                        if matches!(item.as_ref(), TurnItem::UserMessage(item)
                            if &item.message_id == message_id
                                && item.status != ItemStatus::Pending)
                        {
                            return Ok::<_, Lost>(());
                        }
                    }
                    EventBody::RunCreated(run) | EventBody::RunUpdated(run)
                        if &run.user_message_id == message_id && &run.id != sent_to =>
                    {
                        return Ok(());
                    }
                    _ => {}
                }
            }
        };
        let settled = tokio::select! {
            next = next => { next?; true }
            () = clock.sleep(UNREAD_WAIT) => false,
        };
        if settled || self.run_of_message(thread_id, message_id).await?.as_ref() != Some(sent_to) {
            return Ok(Steer::Moved);
        }
        Ok(Steer::Unread)
    }

    /// What the run's history says of a turn that did not answer the prompt.
    async fn failure(&self, thread_id: &ThreadId, run: &Run) -> Result<String, Lost> {
        // A long-lived task thread holds tens of thousands of items; only the
        // run's errors are needed.
        let filter = RecordFilter {
            turn_item_run_id: Some(run.id.clone()),
            turn_item_types: Some(vec!["error"]),
            turn_item_statuses: Some(vec!["failed"]),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread_id, &[RecordField::TurnItems], filter)
            .await?;
        let failure = talia_rules::latest_root_provider_failure(Some(run), &records.turn_items);
        Ok(failure.map_or_else(
            || unsuccessful(run.status).to_owned(),
            |failure| failure.message.to_string(),
        ))
    }
}

enum Steer {
    /// The turn read it.
    Read,
    /// It moved, or settled: the watch looks again.
    Moved,
    Unread,
}
