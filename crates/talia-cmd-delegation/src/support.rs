//! Errors, optional fields and event scopes, as every module here needs them.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use talia_kernel::{Decide, DispatchError, Env, ReadError, Reads, RecordFilter, cause};
use talia_model::*;
use talia_provider::{AdapterCatalog, ProviderAdapter};
use talia_rules::provider_turn_for_run;

/// The value of a field that may be absent or `undefined`.
pub(crate) fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Upstream's `OrchestratorProjectionError`.
pub(crate) fn projection(
    thread_id: &ThreadId,
    error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> DispatchError {
    DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    }
}

/// `getThreadRecords`, outside or inside a decision.
pub(crate) async fn read(
    reads: &Arc<dyn Reads>,
    thread_id: &ThreadId,
    fields: &[RecordField],
    filter: RecordFilter,
) -> Result<ThreadRecords, DispatchError> {
    let records = reads.thread_records(thread_id, fields, filter).await;
    records.map_err(|error| projection(thread_id, error))
}

/// What a step reads with, in a command's decision or outside one.
#[derive(Clone, Copy)]
pub(crate) struct Records<'a> {
    pub env: &'a Env,
    pub reads: &'a Arc<dyn Reads>,
}

impl Records<'_> {
    pub async fn of(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, DispatchError> {
        read(self.reads, thread_id, fields, filter).await
    }

    pub async fn message_count(&self, thread_id: &ThreadId) -> Result<u64, DispatchError> {
        let count = self.reads.message_count(thread_id).await;
        count.map_err(|error| projection(thread_id, error))
    }

    /// A restart, or a failed start, still owes this run a continuation
    /// (`awaitsRestartContinuation`).
    pub async fn awaits_continuation(&self, run: &Run) -> Result<bool, DispatchError> {
        let effect = format!("effect:restart-continuation:{}", run.id);
        let unsettled = self.reads.effect_is_unsettled(&effect).await;
        unsettled.map_err(|error| projection(&run.thread_id, error))
    }
}

pub(crate) async fn thread(
    reads: &Arc<dyn Reads>,
    thread_id: &ThreadId,
) -> Result<Thread, DispatchError> {
    let found = reads.find_thread(thread_id).await;
    found
        .and_then(|found| found.ok_or_else(|| ReadError::NotFound(thread_id.clone())))
        .map_err(|error| projection(thread_id, error))
}

/// One run with a node of the thread and what the run's current turn is found
/// from (`getRunProviderRecords`, `ProjectionStore.ts:9843`).
pub(crate) async fn run_provider_records(
    reads: &Arc<dyn Reads>,
    thread_id: &ThreadId,
    run_id: &RunId,
    node_id: &NodeId,
) -> Result<ThreadRecords, DispatchError> {
    let filter = RecordFilter {
        run_ids: Some(vec![run_id.clone()]),
        node_ids: Some(vec![node_id.clone()]),
        ..Default::default()
    };
    let fields = [RecordField::Runs, RecordField::Nodes];
    let mut records = read(reads, thread_id, &fields, filter).await?;
    let run = records.runs.first();
    let attempts: Vec<RunAttemptId> = run
        .and_then(|run| run.active_attempt_id.clone())
        .into_iter()
        .collect();
    let threads = run.and_then(|run| run.provider_thread_id.clone());
    let filter = RecordFilter {
        provider_thread_ids: Some(threads.into_iter().collect()),
        provider_turn_attempt_ids: Some(attempts.clone()),
        attempt_ids: Some(attempts),
        ..Default::default()
    };
    let fields = [
        RecordField::ProviderThreads,
        RecordField::ProviderTurns,
        RecordField::Attempts,
    ];
    let provider = read(reads, thread_id, &fields, filter).await?;
    records.provider_threads = provider.provider_threads;
    records.provider_turns = provider.provider_turns;
    records.attempts = provider.attempts;
    // A steered run's attempt can point at a turn that another attempt started.
    let named = { records.attempts.first() }.and_then(|attempt| attempt.provider_turn_id.clone());
    if let (true, Some(turn)) = (records.provider_turns.is_empty(), named) {
        records.provider_turns = turns_by_id(reads, thread_id, turn).await?;
    }
    Ok(records)
}

pub(crate) async fn turns_by_id(
    reads: &Arc<dyn Reads>,
    thread_id: &ThreadId,
    turn: ProviderTurnId,
) -> Result<Vec<ProviderTurn>, DispatchError> {
    let filter = RecordFilter {
        provider_turn_ids: Some(vec![turn]),
        ..Default::default()
    };
    let records = read(reads, thread_id, &[RecordField::ProviderTurns], filter).await?;
    Ok(records.provider_turns)
}

/// The turn a run's agent works in now.
pub(crate) fn current_turn(records: &ThreadRecords, run: &Run) -> Option<ProviderTurnId> {
    provider_turn_for_run(records, run).map(|turn| turn.id.clone())
}

/// Stop leaves a mark in the thread; the run may still read as running
/// (`hasRunInterruptRequest`).
pub(crate) async fn stop_reached(
    reads: &Arc<dyn Reads>,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> Result<bool, DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(vec!["run_interrupt_request"]),
        turn_item_run_id: Some(run_id.clone()),
        ..Default::default()
    };
    let records = read(reads, thread_id, &[RecordField::TurnItems], filter).await?;
    Ok(records.turn_items.iter().any(|item| {
        matches!(item, TurnItem::RunInterruptRequest(mark)
            if mark.status != talia_contracts::OrchestrationV2TurnItemStatus::Cancelled
                && mark.run_id.as_ref() == Some(run_id))
    }))
}

/// `mapDispatchError`: a failure inside a decision names its command.
pub(crate) fn of_command(
    cx: &Decide<'_>,
    command: &Command,
    error: DispatchError,
) -> DispatchError {
    cx.fail(command, cause(error))
}

pub(crate) async fn adapter(
    adapters: Option<&Arc<dyn AdapterCatalog>>,
    command: &Command,
    instance: &ProviderInstanceId,
) -> Result<Arc<dyn ProviderAdapter>, DispatchError> {
    let found = match adapters {
        Some(adapters) => adapters.get(instance).await,
        None => None,
    };
    found.ok_or_else(|| DispatchError::Adapter {
        command_id: command.command_id().clone(),
        provider_instance_id: instance.clone(),
        cause: Some(cause(match instance.as_str() {
            "grok" => "The legacy Grok Build ACP integration was retired. Choose another provider to continue.".to_owned(),
            _ => format!("No orchestration provider adapter is registered for {instance}."),
        })),
    })
}

/// The parts of an event that upstream spreads into it beside its payload.
#[derive(Clone)]
pub(crate) struct Scope {
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub node_id: Option<NodeId>,
    pub instance: Option<ProviderInstanceId>,
    pub driver: Option<ProviderDriverKind>,
    pub at: Timestamp,
}

impl Scope {
    pub fn new(thread_id: &ThreadId, at: Timestamp) -> Self {
        Self {
            thread_id: thread_id.clone(),
            run_id: None,
            node_id: None,
            instance: None,
            driver: None,
            at,
        }
    }

    /// The thread, run, node, driver and agent of a task.
    pub fn of_task(task: &Subagent, at: Timestamp) -> Self {
        Self {
            thread_id: task.thread_id.clone(),
            run_id: task.run_id.clone(),
            node_id: Some(task.id.clone()),
            instance: Some(task.provider_instance_id.clone()),
            driver: Some(task.driver.clone()),
            at,
        }
    }

    /// The thread, run, root node and agent of a run.
    pub fn of_run(run: &Run, at: Timestamp) -> Self {
        Self {
            thread_id: run.thread_id.clone(),
            run_id: Some(run.id.clone()),
            node_id: run.root_node_id.clone(),
            instance: Some(run.provider_instance_id.clone()),
            driver: None,
            at,
        }
    }

    pub fn draft(&self, body: EventBody) -> EventDraft {
        let mut draft = EventDraft::new(self.thread_id.clone(), self.at, body);
        draft.run_id = self.run_id.clone();
        draft.node_id = self.node_id.clone();
        draft.provider_instance_id = self.instance.clone();
        draft.driver = self.driver.clone();
        draft
    }
}
