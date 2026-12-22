//! What both a new run and a message for the running turn ask other crates.

use std::collections::HashSet;
use std::sync::Arc;

use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_provider::ProviderAdapter;

use crate::Services;
use crate::refuse::{failed, projection, unbuilt};

/// Stored records of the command's thread, failing as `mapDispatchError` does.
pub(crate) async fn read(
    cx: &Decide<'_>,
    command: &Command,
    fields: &[RecordField],
    filter: RecordFilter,
) -> Result<ThreadRecords, DispatchError> {
    let read = { cx.reads }.thread_records(command.thread_id(), fields, filter);
    read.await.map_err(|error| failed(cx, command, error))
}

/// Stop leaves a mark in the thread; the run may still read as running
/// (`stopReachedRun`).
pub(crate) async fn stop_reached(
    cx: &Decide<'_>,
    command: &Command,
    run_id: &RunId,
) -> Result<bool, DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(vec!["run_interrupt_request"]),
        turn_item_run_id: Some(run_id.clone()),
        ..Default::default()
    };
    let marks = read(cx, command, &[RecordField::TurnItems], filter).await?;
    Ok(marks.turn_items.iter().any(|item| {
        matches!(item, TurnItem::RunInterruptRequest(mark)
            if mark.status != talia_contracts::OrchestrationV2TurnItemStatus::Cancelled
                && mark.run_id.as_ref() == Some(run_id))
    }))
}

/// The adapter of an instance; its lookup error is upstream's.
pub(crate) async fn adapter(
    services: &Services,
    instance: &ProviderInstanceId,
) -> Result<Arc<dyn ProviderAdapter>, AdapterMissing> {
    let adapter = match services.adapters.get() {
        Some(adapters) => adapters.get(instance).await,
        None => None,
    };
    adapter.ok_or_else(|| AdapterMissing(instance.clone()))
}

/// [`adapter`], failing as `mapDispatchError` does.
pub(crate) async fn dispatch_adapter(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    instance: &ProviderInstanceId,
) -> Result<Arc<dyn ProviderAdapter>, DispatchError> {
    let found = adapter(services, instance).await;
    found.map_err(|error| failed(cx, command, error))
}

/// The folder the policy names for a thread's turns (`resolveCheckpointCwd`).
pub(crate) async fn policy_cwd(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    thread: &Thread,
    selection: &ModelSelection,
) -> Result<Option<String>, DispatchError> {
    let Some(policy) = services.policy.get() else {
        return Err(unbuilt(cx, command, "Finding the folder of a thread"));
    };
    let policy = policy.resolve(thread, selection, false).await;
    Ok(policy.map_err(|error| cx.fail(command, error))?.cwd)
}

/// See `start::new_session_id`.
pub(crate) fn new_session_id(
    cx: &Decide<'_>,
    command: &Command,
    capabilities: &ProviderCapabilities,
    instance: &ProviderInstanceId,
) -> Result<ProviderSessionId, DispatchError> {
    let shared = { &capabilities.sessions }.supports_multiple_provider_threads_per_session;
    if shared {
        return Ok(derive::provider_session(instance));
    }
    let uuid = cx.env.uuids.v4();
    let thread = command.thread_id().as_str();
    let id = talia_prims::ids::provider_session(instance.as_str(), thread, &uuid);
    ProviderSessionId::new(id).map_err(|error| failed(cx, command, error))
}

/// The compactions that may have retired a provider thread
/// (`readProviderThreadsRetiredByCompaction`): none while the thread's own
/// conversation ran on one instance.
pub(crate) async fn compactions(
    cx: &Decide<'_>,
    records: &ThreadRecords,
) -> Result<Vec<TurnItem>, DispatchError> {
    let thread_id = &records.thread.id;
    let roots = records.provider_threads.iter().filter(|thread| {
        thread.app_thread_id.as_ref() == Some(thread_id) && thread.owner_node_id.is_none()
    });
    let instances: HashSet<_> = roots.map(|thread| &thread.provider_instance_id).collect();
    if instances.len() < 2 {
        return Ok(Vec::new());
    }
    let filter = RecordFilter {
        turn_item_types: Some(vec!["compaction"]),
        turn_item_statuses: Some(vec!["completed"]),
        ..Default::default()
    };
    let read = { cx.reads }.thread_records(thread_id, &[RecordField::TurnItems], filter);
    let read = read.await.map_err(|error| projection(thread_id, error))?;
    Ok(read.turn_items)
}

/// Upstream's `nextTurnItemOrdinal`. `created_here`: the thread has no stored
/// rows yet.
pub(crate) async fn next_item_ordinal(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    loaded: &[TurnItem],
    created_here: bool,
) -> Result<u64, DispatchError> {
    let stored = match created_here {
        true => 1,
        false => { cx.reads.next_turn_item_ordinal(thread_id).await }
            .map_err(|error| projection(thread_id, error))?,
    };
    let loaded = loaded.iter().filter_map(|item| match item {
        TurnItem::UserMessage(item) => Some(item.ordinal + 1),
        TurnItem::Error(item) => Some(item.ordinal + 1),
        _ => None,
    });
    Ok(loaded.max().unwrap_or(0).max(stored))
}

/// `ProviderAdapterRegistryLookupError`.
#[derive(Debug, thiserror::Error)]
#[error("{}", missing(.0))]
pub(crate) struct AdapterMissing(pub ProviderInstanceId);

fn missing(instance: &ProviderInstanceId) -> String {
    if instance.as_str() == "grok" {
        return "The legacy Grok Build ACP integration was retired. Choose another provider to continue.".to_owned();
    }
    format!("No orchestration provider adapter is registered for {instance}.")
}
