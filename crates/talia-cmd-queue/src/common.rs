//! Reading, writing and errors, as every module here needs them.

use std::error::Error;
use std::sync::Arc;

use talia_kernel::{
    Cause, DispatchError, PendingEffect, ReadError, RecentRuns, RecordFilter, SettledSubagents,
    Write, cause,
};
use talia_model::*;
use talia_provider::{KnownFailure, ProviderAdapter};
use talia_rules as rules;

use crate::Queue;

/// The value of a field that may be absent or `undefined`.
pub(crate) fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

/// `...(x === undefined ? {} : { x })`: the field is left out without a value.
pub(crate) fn optional<T: Clone>(field: &Option<Option<T>>) -> Option<Option<T>> {
    value(field).cloned().map(Some)
}

pub(crate) fn is_held(run: &Run) -> bool {
    run.queue_held == Some(Some(true))
}

/// The command a queued run starts under.
pub(crate) fn start_command(run_id: &RunId) -> CommandId {
    let id = CommandId::new(format!("command:system:start-queued:{run_id}"));
    id.expect("the id has a prefix")
}

/// Upstream's `OrchestratorDispatchError` of a queued start.
pub(crate) fn failed(
    run_id: &RunId,
    why: impl Into<Box<dyn Error + Send + Sync>>,
) -> DispatchError {
    DispatchError::Dispatch {
        command_id: start_command(run_id),
        command_type: "message.dispatch",
        cause: Some(cause(why)),
    }
}

/// The same with a cause that is already one.
pub(crate) fn failed_by(run_id: &RunId, why: Cause) -> DispatchError {
    DispatchError::Dispatch {
        command_id: start_command(run_id),
        command_type: "message.dispatch",
        cause: Some(why),
    }
}

/// A case upstream handles and this server does not. The thread shows it.
pub(crate) fn unbuilt(run_id: &RunId, what: &str) -> DispatchError {
    let why = format!("{what} is not available on this server yet");
    failed(run_id, KnownFailure(why))
}

/// Upstream's `OrchestratorProjectionError`.
pub(crate) fn projection(
    thread_id: &ThreadId,
    error: impl Into<Box<dyn Error + Send + Sync>>,
) -> DispatchError {
    DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    }
}

/// A `run.updated` outside a start, as every hold and release writes it.
pub(crate) fn run_updated(run: Run, now: Timestamp) -> EventDraft {
    let (thread, id) = (run.thread_id.clone(), run.id.clone());
    let instance = run.provider_instance_id.clone();
    let body = EventBody::RunUpdated(Box::new(run));
    EventDraft::new(thread, now, body)
        .run(id)
        .instance(instance)
}

/// `ProviderAdapterRegistryLookupError`.
fn adapter_missing(instance: &ProviderInstanceId) -> String {
    if instance.as_str() == "grok" {
        return "The legacy Grok Build ACP integration was retired. Choose another provider to continue.".to_owned();
    }
    format!("No orchestration provider adapter is registered for {instance}.")
}

impl Queue {
    pub(crate) fn now(&self) -> Timestamp {
        self.services().env.get().now()
    }

    pub(crate) async fn read(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, DispatchError> {
        let reads = self.services().reads.get();
        let read = reads.thread_records(thread_id, fields, filter).await;
        read.map_err(|error| projection(thread_id, error))
    }

    /// `awaitsCheckpointCapture`: a completed run holds its thread until its
    /// turn-end capture is stored.
    pub(crate) async fn awaits_capture(&self, run: &Run) -> Result<bool, DispatchError> {
        if run.status != RunStatus::Completed || run.checkpoint_id.is_some() {
            return Ok(false);
        }
        let capture = capture_effect(&run.id);
        match { self.services().reads.get() }
            .effect_is_unsettled(&capture)
            .await
        {
            Ok(unsettled) => Ok(unsettled),
            // Upstream goes on without the answer.
            Err(ReadError::Failed { .. }) => Ok(false),
            Err(error) => Err(projection(&run.thread_id, error)),
        }
    }

    /// `readCommandProjection`: what a decision about the thread depends on.
    pub(crate) async fn command_records(
        &self,
        thread_id: &ThreadId,
        recent: Option<RecentRuns>,
    ) -> Result<ThreadRecords, DispatchError> {
        const FIELDS: &[RecordField] = &[
            RecordField::Runs,
            RecordField::Attempts,
            RecordField::Nodes,
            RecordField::Subagents,
            RecordField::ProviderSessions,
            RecordField::ProviderThreads,
            RecordField::ProviderTurns,
            RecordField::RuntimeRequests,
            RecordField::Messages,
            RecordField::TurnItems,
            RecordField::CheckpointScopes,
            RecordField::ContextTransfers,
        ];
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_message", "error"]),
            message_roles: Some(vec!["user"]),
            omit_settled_leaf_nodes: true,
            omit_settled_subagents: SettledSubagents::Omit,
            omit_settled_subagent_records: true,
            context_transfer_statuses: Some(vec!["pending"]),
            recent_command_runs: recent,
            ..Default::default()
        };
        let mut records = self.read(thread_id, FIELDS, filter).await?;
        let latest = rules::latest_started_run(&records.runs).cloned();
        if let Some(latest) = latest
            && self.awaits_capture(&latest).await?
        {
            for run in records.runs.iter_mut().filter(|run| run.id == latest.id) {
                run.status = RunStatus::Waiting;
                run.completed_at = None;
            }
        }
        Ok(records)
    }

    /// `writeSystemEvents`.
    pub(crate) async fn write(
        &self,
        thread_id: &ThreadId,
        drafts: Vec<EventDraft>,
        effects: Vec<PendingEffect>,
    ) -> Result<(), DispatchError> {
        let env = self.services().env.get();
        let events = drafts.into_iter();
        let write = Write {
            events: events.map(|draft| draft.with_id(env.event_id())).collect(),
            effects,
            ..Write::default()
        };
        let written = self.services().sink.get().write(write).await;
        written
            .map(drop)
            .map_err(|error| projection(thread_id, error))
    }

    pub(crate) async fn adapter(
        &self,
        run_id: &RunId,
        instance: &ProviderInstanceId,
    ) -> Result<Arc<dyn ProviderAdapter>, DispatchError> {
        let adapter = match self.services().adapters.get() {
            Some(adapters) => adapters.get(instance).await,
            None => None,
        };
        adapter.ok_or_else(|| failed(run_id, adapter_missing(instance)))
    }

    /// Upstream's `nextTurnItemOrdinal`.
    pub(crate) async fn next_item_ordinal(
        &self,
        thread_id: &ThreadId,
    ) -> Result<u64, DispatchError> {
        let next = self
            .services()
            .reads
            .get()
            .next_turn_item_ordinal(thread_id);
        next.await.map_err(|error| projection(thread_id, error))
    }
}

pub(crate) fn capture_effect(run_id: &RunId) -> String {
    format!("effect:checkpoint.capture:{run_id}")
}
