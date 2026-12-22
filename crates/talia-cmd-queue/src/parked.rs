//! A message sent while a turn was still starting waits for that turn. Once the
//! agent reports it as running, the message joins it (`deliverDeferredSteers`,
//! `Orchestrator.ts:20185-20270`).

use async_trait::async_trait;
use talia_contracts::{
    OrchestrationV2CommandQueuedMessagePromoteToSteer as Promote,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
};
use talia_kernel::{Cause, Reactor, ReadError, RecordFilter, cause};
use talia_model::*;

use crate::Queue;
use crate::common::value;

/// The reactor. Upstream remembers which turns it has looked at; the read is
/// small, so this one looks again.
pub(crate) struct ParkedSteers(pub Queue);

#[async_trait]
impl Reactor for ParkedSteers {
    fn name(&self) -> &'static str {
        "parked-steers"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        matches!(&event.event.body, EventBody::ProviderTurnUpdated(turn)
            if turn.status == TurnStatus::Running)
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let EventBody::ProviderTurnUpdated(turn) = &event.event.body else {
            return Ok(());
        };
        let services = self.0.services();
        let dispatcher = services.dispatcher.get();
        let thread_id = &event.event.thread_id;
        let lock = dispatcher.lock_thread(thread_id).await;
        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Queued, RunStatus::Running]),
            ..Default::default()
        };
        let read = { services.reads.get() }.thread_records(thread_id, &[RecordField::Runs], filter);
        let runs = match read.await {
            Ok(records) => records.runs,
            // A nested subagent's thread has no queue.
            Err(ReadError::NotFound(_)) => return Ok(()),
            Err(error) => return Err(cause(error)),
        };
        let target = runs.iter().find(|run| {
            run.status == RunStatus::Running && run.active_attempt_id == turn.run_attempt_id
        });
        let Some((target, attempt)) = target.zip(turn.run_attempt_id.as_ref()) else {
            return Ok(());
        };
        let mut parked: Vec<&Run> = { runs.iter() }
            .filter(|run| {
                run.status == RunStatus::Queued
                    && value(&run.steer_when_ready_run_id) == Some(&target.id)
            })
            .collect();
        parked.sort_by_key(|run| value(&run.queue_position).copied().unwrap_or(run.ordinal));
        for run in parked {
            let id = format!("command:deferred-steer:{}:{}:{attempt}", run.id, target.id);
            let promote = ClientCommand::QueuedMessagePromoteToSteer(Promote {
                r#type: Default::default(),
                command_id: CommandId::new(id).map_err(cause)?,
                thread_id: thread_id.clone(),
                queued_run_id: run.id.clone(),
                target_run_id: target.id.clone(),
                unattended: None,
            });
            // One that is refused stays queued and runs next.
            if let Err(error) = dispatcher.dispatch_held(&lock, promote.into()).await {
                tracing::warn!(
                    %thread_id,
                    run_id = %run.id,
                    error = &error as &dyn std::error::Error,
                    "failed to deliver a deferred steer"
                );
            }
        }
        Ok(())
    }
}
