//! What follows when a run ends (`handleRunUpdate`,
//! `Orchestrator.ts:20033-20146`).

use async_trait::async_trait;
use talia_contracts::OrchestrationV2Actor as Actor;
use talia_kernel::{Cause, DispatchError, Reactor, RecordFilter, ThreadGuard, cause};
use talia_model::*;
use talia_rules as rules;

use crate::Queue;
use crate::common::{capture_effect, is_held, run_updated, value};
use crate::start::Options;

fn is_over(run: &Run) -> bool {
    rules::delegated_task_terminal_status(run.status).is_some()
}

#[async_trait]
impl Reactor for Queue {
    fn name(&self) -> &'static str {
        "queue"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        // What startup repairs is not news; it starts the queues itself.
        let repaired = { event.command_id.as_ref() }
            .is_some_and(|id| id.as_str().starts_with("command:runtime-reconcile:"));
        matches!(&event.event.body, EventBody::RunUpdated(run) if is_over(run) && !repaired)
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let EventBody::RunUpdated(run) = &event.event.body else {
            return Ok(());
        };
        let queued = match self.awaits_capture(run).await.map_err(cause)? {
            true => {
                self.react_after_failed_capture(run.as_ref().clone());
                Ok(())
            }
            false => self.react(run, false).await,
        };
        // Outside this thread's lock: the hook takes the parent's.
        let parent = match self.services().delegation.get() {
            Some(delegation) => delegation.child_run_ended(&run.thread_id, run).await,
            None => Ok(()),
        };
        queued.and(parent).map_err(cause)
    }
}

impl Queue {
    /// A capture that succeeds repeats the run's update; one that fails says
    /// nothing, so wait for it.
    fn react_after_failed_capture(&self, run: Run) {
        if !self.captures().insert(run.id.clone()) {
            return;
        }
        let queue = self.clone();
        self.later(async move {
            let outbox = queue.services().outbox.get();
            let ended = outbox.wait_settled(&capture_effect(&run.id)).await;
            queue.captures().remove(&run.id);
            let result = match ended {
                Ok(true) => queue.react(&run, true).await.map_err(cause),
                Ok(false) => Ok(()),
                Err(error) => Err(cause(error)),
            };
            if let Err(error) = result {
                tracing::warn!(
                    thread_id = %run.thread_id,
                    run_id = %run.id,
                    error = &*error as &dyn std::error::Error,
                    "failed to react to a failed checkpoint capture"
                );
            }
        });
    }

    async fn react(&self, run: &Run, after_failed_capture: bool) -> Result<(), DispatchError> {
        let thread_id = &run.thread_id;
        if let Some(delegation) = self.services().delegation.get()
            && let Err(error) = delegation.run_ended(run).await
        {
            tracing::warn!(
                %thread_id,
                run_id = %run.id,
                error = &error as &dyn std::error::Error,
                "failed to settle the wake of delegated tasks"
            );
        }
        let lock = { self.services().dispatcher.get() }
            .lock_thread(thread_id)
            .await;
        if run.status == RunStatus::Completed {
            self.release_unattended_holds(&lock, &run.id).await?;
        }
        let ended = vec![Some(run.id.clone())];
        if let Err(error) = self.requeue_unread(&lock, Some(ended)).await {
            let error = &error as &dyn std::error::Error;
            tracing::warn!(%thread_id, error, "failed to read unread steers");
        }
        if after_failed_capture {
            // A newer run that ended since has its own reaction.
            let fields = &[RecordField::Runs];
            let runs = self
                .read(thread_id, fields, RecordFilter::default())
                .await?;
            let latest = rules::latest_started_run(&runs.runs);
            if latest.is_none_or(|latest| latest.id != run.id) {
                return Ok(());
            }
        }
        let options = Options {
            ended_run_id: Some(run.id.clone()),
            failed_run_id: (run.status == RunStatus::Failed).then(|| run.id.clone()),
            ..Default::default()
        };
        self.start(&lock, options).await.map(drop)
    }

    /// A hold waits for a person to look at what they queued. Nobody looks at
    /// messages from agents, the server or schedules, so a later run that
    /// completes releases those, unless it was stopped
    /// (`releaseUnattendedHolds`, `Orchestrator.ts:4035-4078`).
    async fn release_unattended_holds(
        &self,
        lock: &ThreadGuard,
        completed: &RunId,
    ) -> Result<(), DispatchError> {
        let thread_id = lock.thread_id();
        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Queued]),
            ..Default::default()
        };
        let queued = self.read(thread_id, &[RecordField::Runs], filter).await?;
        let mut held: Vec<Run> = queued.runs.into_iter().filter(is_held).collect();
        if held.is_empty() {
            return Ok(());
        }
        held.sort_by_key(|run| run.ordinal);
        let filter = RecordFilter {
            message_ids: Some(held.iter().map(|run| run.user_message_id.clone()).collect()),
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_statuses: Some(vec!["completed"]),
            turn_item_run_ids: Some(vec![Some(completed.clone())]),
            ..Default::default()
        };
        let fields = &[
            RecordField::Runs,
            RecordField::Messages,
            RecordField::TurnItems,
        ];
        let records = self.read(thread_id, fields, filter).await?;
        // Only the newest run completing shows that the thread moved past the
        // hold, not a late update of an older one.
        let latest = rules::latest_executed_run(&records.runs);
        if latest.is_none_or(|latest| latest.id != *completed)
            || !records.turn_items.is_empty()
            || rules::worktree_setup_pending(&records.thread, &records.runs)
        {
            return Ok(());
        }
        held.retain(|run| {
            records.messages.iter().any(|message| {
                message.id == run.user_message_id
                    && (message.created_by != Actor::User
                        || value(&message.scheduled_task_id).is_some())
            })
        });
        if held.is_empty() {
            return Ok(());
        }
        let now = self.now();
        let events = held.into_iter().map(|mut run| {
            run.queue_held = Some(Some(false));
            run_updated(run, now)
        });
        self.write(thread_id, events.collect(), Vec::new()).await
    }
}
