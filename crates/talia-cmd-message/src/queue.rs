//! A message that waits behind a run (`Orchestrator.ts:9538-9957`). It stores
//! the run it will become, and no turn item yet.

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CommandRunInterrupt as RunInterrupt,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2TurnItemNotification as NotificationItem,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemUserMessage as UserMessage,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_kernel::{Decide, DispatchError};
use talia_model::*;
use talia_rules as rules;

use crate::dispatch::{Delivery, Send, Stop, load_runs};
use crate::output;
use crate::records::NewRun;
use crate::refuse::{failed, optional, value};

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
        text: send.text(),
        notification: send.notification().cloned(),
        wake: send.wake.clone(),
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
        let compactions = send.compactions().await?;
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
    output::owe(&mut run, message, &records.runs);
    run.status = RunStatus::Queued;
    run.explicit_queue = optional(&message.explicit_queue);
    run.delegated_task_id = delivery.continued_task.map(Some);
    let queued = || { records.runs.iter() }.filter(|run| run.status == RunStatus::Queued);
    let is_held = queued().any(|run| run.queue_held == Some(Some(true)));
    let source = value(&message.steer_follow_up_of_run_id);
    let source = records.runs.iter().find(|run| Some(&run.id) == source);
    // A cancelled run may or may not have shown its agent the message, so a
    // person decides.
    let source_cancelled = source.is_some_and(|run| run.status == RunStatus::Cancelled);
    // Only a launch notice is sent again after Stop, and it waits for a person too.
    let stopped = match value(&message.steer_follow_up_of_run_id) {
        Some(run_id) => send.stop_reached(run_id).await?,
        None => false,
    };
    let stop = delivery.ahead.stop;
    if setup_failed
        || stopped
        || source_cancelled
        || (is_held
            && !released
            && !stop.as_ref().is_some_and(|stop| stop.skips_held_queue)
            && !skips_hold(&send).await?)
    {
        run.queue_held = Some(Some(true));
    }
    let existing = existing_item(&send, source.is_some()).await?;
    let steered = value(&message.steer_follow_up_after_run_ordinal)
        .map(|after| steered_position(records, *after, existing.as_deref()));
    run.queue_position = Some(Some(match (&stop, steered) {
        (Some(_), _) => 1,
        (None, Some(position)) => position,
        (None, None) => queued().map(queue_position).max().unwrap_or(0) + 1,
    }));
    run.steer_when_ready_run_id = delivery.ahead.steer_when_ready.map(Some);
    let behind_it: Vec<Run> = queued()
        .filter(|run| steered.is_some_and(|position| queue_position(run) >= position))
        .cloned()
        .collect();

    let (cx, command) = (send.cx, send.command);
    if let Some(thread) = reserved {
        cx.emit(new.draft(EventBody::ProviderThreadUpdated(Box::new(thread))));
    }
    new.emit(cx, EventBody::RunCreated(Box::new(run)));
    for mut later in behind_it {
        later.queue_position = Some(Some(queue_position(&later) + 1));
        let (id, instance) = (later.id.clone(), later.provider_instance_id.clone());
        let body = EventBody::RunUpdated(Box::new(later));
        let event = EventDraft::new(message.thread_id.clone(), now, body);
        cx.emit(event.run(id).instance(instance));
    }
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
    let Some(stop) = stop else {
        return Ok(());
    };
    let records = load_runs(cx, &message.thread_id, None, false).await?;
    put_first(cx, &records, &new.run_id, now);
    stop_run(cx, command, &stop).await;
    Ok(())
}

/// The card the message already has. One the agent did not read keeps it, also
/// when the run it was sent into is not among the recent ones.
async fn existing_item(
    send: &Send<'_, '_>,
    follows_up: bool,
) -> Result<Option<Box<UserMessage>>, DispatchError> {
    let message_id = &send.message.message_id;
    let loaded = { send.records.turn_items.iter() }.find_map(|item| match item {
        TurnItem::UserMessage(item) if item.message_id == *message_id => Some(item.clone()),
        _ => None,
    });
    if loaded.is_some() || !follows_up {
        return Ok(loaded);
    }
    let id = derive::user_turn_item(message_id);
    let stored = { send.cx.reads.turn_item(&send.message.thread_id, &id) }.await;
    let sent_into = value(&send.message.steer_follow_up_of_run_id);
    match stored.map_err(|error| failed(send.cx, send.command, error))? {
        Some(TurnItem::UserMessage(item)) => Ok(Some(item)),
        // A launch notice joined its turn as a notification and waits as a message.
        Some(TurnItem::Notification(card)) if card.run_id.as_ref() == sent_into => {
            Ok(Some(as_message(send, *card)))
        }
        _ => Ok(None),
    }
}

fn as_message(send: &Send<'_, '_>, card: NotificationItem) -> Box<UserMessage> {
    let message = send.message;
    Box::new(UserMessage {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: card.id,
        thread_id: card.thread_id,
        run_id: card.run_id,
        node_id: card.node_id,
        provider_thread_id: card.provider_thread_id,
        provider_turn_id: card.provider_turn_id,
        native_item_ref: card.native_item_ref,
        parent_item_id: card.parent_item_id,
        ordinal: card.ordinal,
        status: ItemStatus::Pending,
        title: card.title,
        started_at: None,
        completed_at: None,
        updated_at: card.updated_at,
        created_by: message.created_by,
        creation_source: message.creation_source,
        r#type: Default::default(),
        message_id: message.message_id.clone(),
        scheduled_task_id: message.scheduled_task_id.clone(),
        sender_thread_id: message.sender_thread_id.clone(),
        linked_sender: message.linked_sender.clone(),
        idle_compaction: message.idle_compaction,
        workflow_script: None,
        retry_of_run_id: message.retry_of_run_id.clone(),
        fresh_context: None,
        input_intent: InputIntent::QueuedTurn,
        text: send.text(),
        text_omitted: None,
        context: message.context.clone(),
        attachments: message.attachments.clone(),
        model_switch: None,
    })
}

/// A message the agent did not read goes behind what was queued before it was
/// sent (`after`), and behind earlier ones that came back the same way: those
/// have newer runs, but keep their place in the timeline.
fn steered_position(records: &ThreadRecords, after: u64, own: Option<&UserMessage>) -> u64 {
    let earlier: HashSet<&MessageId> = { records.turn_items.iter() }
        .filter_map(|item| match item {
            TurnItem::UserMessage(item) if own.is_some_and(|own| item.ordinal < own.ordinal) => {
                Some(&item.message_id)
            }
            _ => None,
        })
        .collect();
    let before = records.runs.iter().filter(|run| {
        run.status == RunStatus::Queued
            && (run.ordinal <= after || earlier.contains(&run.user_message_id))
    });
    before.map(queue_position).max().unwrap_or(0) + 1
}

/// A `run.updated` at the run's own node and instance.
pub(crate) fn run_updated(run: Run, now: Timestamp) -> EventDraft {
    let (thread_id, id) = (run.thread_id.clone(), run.id.clone());
    let (node, instance) = (run.root_node_id.clone(), run.provider_instance_id.clone());
    let body = EventBody::RunUpdated(Box::new(run));
    let mut event = EventDraft::new(thread_id, now, body);
    event.node_id = node;
    event.run(id).instance(instance)
}

/// Moves every other queued message behind `first`. Automatic completions have
/// their own order (`stopRunForQueuedCommand`, `Orchestrator.ts:16888`).
pub(crate) fn put_first(
    cx: &mut Decide<'_>,
    records: &ThreadRecords,
    first: &RunId,
    now: Timestamp,
) {
    let others = rules::queued_runs_in_delivery_order(records).into_iter();
    let others =
        others.filter(|run| run.id != *first && !rules::is_automatic_completion_run(records, run));
    for (run, position) in others.zip(2..) {
        if value(&run.queue_position) == Some(&position) {
            continue;
        }
        let mut run = run.clone();
        run.queue_position = Some(Some(position));
        cx.emit(run_updated(run, now));
    }
}

/// Stops the run in the way, as Stop does. When that is refused the message
/// waits for the turn to end by itself.
pub(crate) async fn stop_run(cx: &mut Decide<'_>, command: &Command, stop: &Stop) {
    let interrupt = Command::from(ClientCommand::RunInterrupt(RunInterrupt {
        r#type: Default::default(),
        command_id: command.command_id().clone(),
        thread_id: command.thread_id().clone(),
        run_id: stop.run_id.clone(),
        reason: Some(Some(stop.reason.to_owned())),
        hold_queue: None,
    }));
    // The interrupt reads only its own events, and a refused one may have
    // written some.
    let own = std::mem::take(&mut cx.plan);
    let interrupted = cx.nested(&interrupt).await;
    let theirs = std::mem::replace(&mut cx.plan, own);
    if let Err(error) = interrupted {
        let (thread, run) = (command.thread_id().as_str(), stop.run_id.as_str());
        tracing::warn!(thread, run, %error, "queued command could not stop the running turn");
        return;
    }
    cx.plan.events.extend(theirs.events);
    cx.plan.effects.extend(theirs.effects);
    cx.plan.cancel_effects = theirs.cancel_effects;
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
    // An answer to a question leaves the queue as it is.
    let answers = send.cx.preserve_queue_hold && send.sent_from_client();
    Ok(
        !rules::worktree_setup_pending(&records.thread, &records.runs)
            && (from_provider || same_schedule || answers)
            && !send.stop_reached(&active.id).await?,
    )
}
