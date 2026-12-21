//! A message that waits behind a run (`Orchestrator.ts:9538-9957`). It stores
//! the run it will become, and no turn item yet.

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_kernel::{DispatchError, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use crate::dispatch::{Delivery, Send};
use crate::records::NewRun;
use crate::refuse::{failed, optional, projection, value};

/// `behind` is the run that comes first; `setup_failed` when that one never got
/// its worktree, `released` when this message resumed a held queue.
pub(crate) async fn queue(
    send: Send<'_, '_>,
    delivery: Delivery,
    behind: &Run,
    setup_failed: bool,
    released: bool,
) -> Result<(), DispatchError> {
    let (records, message) = (&send.records, send.message);
    if send.waits_for_transfer(TransferType::MergeBack) {
        return Err(send.fail(format!(
            "Thread {} has a pending merge-back transfer; queued merge-back consumption is not implemented yet.",
            message.thread_id
        )));
    }
    let current = send.current_provider_thread();
    let current =
        current.or_else(|| rules::provider_thread_for_run(&records.provider_threads, behind));
    let Some(current) = current else {
        return Err(send.fail(format!(
            "Active run {} has no provider thread for queued dispatch.",
            behind.id
        )));
    };
    let now = send.cx.now();
    let ordinal = rules::next_run_ordinal(&records.runs);
    let run_id = derive::run(&message.thread_id, ordinal);
    let resumes = value(&message.manual_continuation_of_run_id).is_some();
    if resumes {
        // The source is the last run, so only one that waits for a rewind or a
        // worktree is in the way.
        return Err(send.unbuilt("Resuming a thread that is not ready"));
    }
    let new = NewRun {
        message,
        text: message.text.clone(),
        notification: None,
        follows_thread_selection: delivery.follows_thread_selection,
        ordinal,
        attempt_id: derive::run_attempt(&run_id, 1),
        root_node_id: derive::root_node(&run_id),
        run_id,
        now,
        selection: delivery.selection,
    };
    let instance = &new.selection.instance_id;

    let target = if send.is_fresh() {
        None
    } else if instance == &current.provider_instance_id {
        Some(current)
    } else {
        let compactions = compactions(&send).await?;
        let retired = rules::provider_threads_retired_by_compaction(records, &compactions);
        let roots = rules::root_provider_threads_for_provider(records, instance, &retired);
        roots.first().copied()
    };
    let adapter = send.dispatch_adapter(instance).await?;
    let session = target
        .and_then(|thread| thread.provider_session_id.as_ref())
        .and_then(|id| records.provider_sessions.iter().find(|s| &s.id == id));
    let capabilities = match session {
        Some(session) => session.capabilities.clone(),
        None => send.capabilities(&adapter).await?,
    };
    let check = rules::CapabilityCheck {
        command_id: send.command.command_id(),
        thread_id: &message.thread_id,
        provider_instance_id: instance,
        capabilities: &capabilities,
    };
    let queues = check.ensure_queued_messages();
    queues.map_err(|error| failed(send.cx, send.command, error))?;

    let reserved = match target {
        Some(_) => None,
        None => {
            let id = format!("pending:{}", new.run_id);
            let id = derive::provider_thread(adapter.driver(), None, &id);
            Some(new.provider_thread(id, adapter.driver(), None, None))
        }
    };
    let Some(provider_thread) = target.or(reserved.as_ref()) else {
        return Err(send.fail("The queued run has no provider thread."));
    };
    let provider_thread_id = provider_thread.id.clone();
    // The folder is known once the worktree is there.
    let scope = if behind.status == RunStatus::Preparing || setup_failed {
        None
    } else {
        let session_cwd = session.map(|session| session.cwd.as_str());
        let cwd = send.checkpoint_cwd(&new.selection, session_cwd).await?;
        new.checkpoint_scope(&provider_thread_id, cwd)
    };

    let mut run = new.run(&provider_thread_id);
    run.status = RunStatus::Queued;
    run.explicit_queue = optional(&message.explicit_queue);
    run.delegated_task_id = delivery.continued_task.map(Some);
    let queued = || { records.runs.iter() }.filter(|run| run.status == RunStatus::Queued);
    let is_held = queued().any(|run| run.queue_held == Some(Some(true)));
    if setup_failed || (is_held && !released && !skips_hold(&send).await?) {
        run.queue_held = Some(Some(true));
    }
    run.queue_position = Some(Some(queued().map(queue_position).max().unwrap_or(0) + 1));
    let existing = { records.turn_items.iter() }.find_map(|item| match item {
        TurnItem::UserMessage(item) if item.message_id == message.message_id => Some(item.clone()),
        _ => None,
    });

    let cx = send.cx;
    if let Some(thread) = reserved {
        cx.emit(new.draft(EventBody::ProviderThreadUpdated(Box::new(thread))));
    }
    new.emit(cx, EventBody::RunCreated(Box::new(run)));
    let attempt = new.attempt(&provider_thread_id);
    new.emit(cx, EventBody::RunAttemptCreated(Box::new(attempt)));
    let node = new.root_node(&provider_thread_id, scope.as_ref());
    new.emit(cx, EventBody::NodeUpdated(Box::new(node)));
    if let Some(scope) = scope {
        new.emit(cx, EventBody::CheckpointScopeCreated(Box::new(scope)));
    }
    new.emit(cx, EventBody::MessageUpdated(Box::new(new.message())));
    if let Some(mut item) = existing {
        item.run_id = Some(new.run_id.clone());
        item.node_id = Some(new.root_node_id.clone());
        item.provider_thread_id = Some(provider_thread_id);
        item.provider_turn_id = None;
        item.input_intent = InputIntent::QueuedTurn;
        item.status = ItemStatus::Pending;
        item.started_at = None;
        item.completed_at = None;
        item.updated_at = now;
        let item = TurnItem::UserMessage(item);
        new.emit(cx, EventBody::TurnItemUpdated(Box::new(item)));
    }
    Ok(())
}

/// The compactions that may have retired a provider thread
/// (`readProviderThreadsRetiredByCompaction`): none while the thread's own
/// conversation ran on one instance.
async fn compactions(send: &Send<'_, '_>) -> Result<Vec<TurnItem>, DispatchError> {
    let records = &send.records;
    let roots = records.provider_threads.iter().filter(|thread| {
        thread.app_thread_id.as_ref() == Some(&records.thread.id) && thread.owner_node_id.is_none()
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
    let thread_id = &send.message.thread_id;
    let read = { send.cx.reads }.thread_records(thread_id, &[RecordField::TurnItems], filter);
    let read = read.await.map_err(|error| projection(thread_id, error))?;
    Ok(read.turn_items)
}

/// Where a queued run stands among the messages.
fn queue_position(run: &Run) -> u64 {
    value(&run.queue_position).copied().unwrap_or(run.ordinal)
}

/// A provider's own messages and the next occurrence of a running schedule do
/// not inherit another message's hold, unless Stop reached the active run.
async fn skips_hold(send: &Send<'_, '_>) -> Result<bool, DispatchError> {
    let (records, message) = (&send.records, send.message);
    let active = records.runs.iter().find(|run| rules::is_active_run(run));
    let Some(active) = active else {
        return Ok(false);
    };
    let from_provider =
        message.created_by == Actor::Agent && message.creation_source == CreationSource::Provider;
    let same_schedule = send.is_fresh()
        && value(&message.scheduled_task_id).is_some_and(|task| {
            rules::scheduled_run_task_id(active, &records.turn_items) == Some(task.as_str())
        });
    Ok(
        !rules::worktree_setup_pending(&records.thread, &records.runs)
            && (from_provider || same_schedule)
            && !send.stop_reached(&active.id).await?,
    )
}
