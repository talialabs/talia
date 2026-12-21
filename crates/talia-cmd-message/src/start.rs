//! A message that starts a run now, on the provider the thread is on
//! (`Orchestrator.ts:9958-10463`).

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2Notification as Notification,
    OrchestrationV2NotificationSource as Source,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    OrchestrationV2NotificationSourceSystem as System,
    OrchestrationV2ProviderSessionDetached as SessionDetached,
    OrchestrationV2SubagentOrigin as Origin, OrchestrationV2ThreadHistoryOrigin as HistoryOrigin,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
    OrchestrationV2TurnItemCommandExecution as CommandExecution,
    OrchestrationV2TurnItemNotification as NotificationItem,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemUserMessage as UserMessage,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_kernel::{DispatchError, EffectRequest, RecordFilter, cause};
use talia_model::*;
use talia_provider::ProviderAdapter;
use talia_rules as rules;

use crate::context::context_boundary;
use crate::dispatch::{Delivery, Send};
use crate::records::NewRun;
use crate::refuse::{failed, optional, projection, value};
use crate::selection::model_switch_since;

const PREPARING: &str = "Preparing workspace";

/// `deferred` is set for a run that waits until its workspace is ready, with
/// the way it is prepared.
pub(crate) async fn start(
    mut send: Send<'_, '_>,
    delivery: Delivery,
    deferred: Option<Option<WorkspaceStrategy>>,
) -> Result<(), DispatchError> {
    refuse_other_contexts(&send, &delivery).await?;
    let now = send.cx.now();
    let continued = send.current_provider_thread().cloned();
    update_selection(&mut send, &delivery.selection, now);
    let detach = sessions_to_detach(&send, continued.as_ref()).await?;

    let message = send.message;
    let ordinal = rules::next_run_ordinal(&send.records.runs);
    let run_id = derive::run(&message.thread_id, ordinal);
    let resumes = value(&message.manual_continuation_of_run_id).is_some();
    let new = NewRun {
        message,
        text: if resumes {
            String::new()
        } else {
            message.text.clone()
        },
        notification: if resumes { resumed() } else { None },
        follows_thread_selection: delivery.follows_thread_selection,
        ordinal,
        attempt_id: derive::run_attempt(&run_id, 1),
        root_node_id: derive::root_node(&run_id),
        run_id,
        now,
        selection: delivery.selection,
    };

    let instance = &new.selection.instance_id;
    let adapter = send.adapter(instance).await;
    let adapter = adapter.map_err(|error| DispatchError::Adapter {
        command_id: send.command.command_id().clone(),
        provider_instance_id: instance.clone(),
        cause: Some(cause(error)),
    })?;
    let reused = continued.filter(|_| !send.is_fresh());
    let session = match reused.as_ref().and_then(|t| t.provider_session_id.clone()) {
        Some(session) => session,
        None => new_session_id(&send, &adapter, instance).await?,
    };
    let provider_thread = match reused {
        Some(mut thread) => {
            thread.provider_session_id = Some(session.clone());
            thread.last_run_ordinal = Some(ordinal);
            thread.updated_at = now;
            thread
        }
        None => new.provider_thread(
            derive::pending_provider_thread(adapter.driver(), &new.attempt_id),
            adapter.driver(),
            Some(session.clone()),
            Some(ordinal),
        ),
    };
    refuse_during_rewind(&send, &provider_thread).await?;
    let scope = match deferred {
        Some(_) => None,
        None => {
            let cwd = send.checkpoint_cwd(&new.selection, None).await?;
            new.checkpoint_scope(&provider_thread.id, cwd)
        }
    };

    let mut run = new.run(&provider_thread.id);
    run.delegated_task_id = delivery.continued_task.map(Some);
    run.work_started_at = wake_work_started_at(&send);
    if let Some(strategy) = &deferred {
        run.status = RunStatus::Preparing;
        run.workspace_preparation = strategy.clone().map(Some);
    }
    if let Some(source) = value(&message.manual_continuation_of_run_id) {
        let source = send.records.runs.iter().find(|run| &run.id == source);
        run.output_schema = source.and_then(|run| optional(&run.output_schema));
    }
    let item_ordinal = next_item_ordinal(&send).await?;
    let prompt = prompt_item(&send, &new, &provider_thread.id, item_ordinal);
    let preparation = deferred.is_some().then(|| {
        let id = format!("workspace-preparation:{}", new.run_id);
        let id = derive::turn_item_from_provider_item(adapter.driver(), &id);
        preparation_item(&new, id, &provider_thread.id, item_ordinal + 1)
    });

    let cx = &mut *send.cx;
    let provider_thread_id = provider_thread.id.clone();
    let body = EventBody::ProviderThreadUpdated(Box::new(provider_thread));
    let mut event = new.draft(body);
    event.driver = Some(adapter.driver().clone());
    cx.emit(event);
    new.emit(cx, EventBody::RunCreated(Box::new(run)));
    let attempt = new.attempt(&provider_thread_id);
    new.emit(cx, EventBody::RunAttemptCreated(Box::new(attempt)));
    let node = new.root_node(&provider_thread_id, scope.as_ref());
    new.emit(cx, EventBody::NodeUpdated(Box::new(node)));
    if let Some(scope) = scope {
        new.emit(cx, EventBody::CheckpointScopeCreated(Box::new(scope)));
    }
    new.emit(cx, EventBody::MessageUpdated(Box::new(new.message())));
    for item in [Some(prompt), preparation].into_iter().flatten() {
        new.emit(cx, EventBody::TurnItemUpdated(Box::new(item)));
    }
    for old in detach.into_iter().filter(|old| old.id != session) {
        detach_session(&mut send, &old, now);
    }
    if deferred.is_none() {
        let what = format!("provider-turn.start:{}", new.run_id);
        let run_id = new.run_id.clone();
        send.cx
            .effect(send.command, &what, EffectRequest::TurnStart { run_id });
    }
    Ok(())
}

/// Forks, merges, provider switches and imported history hand context over to
/// the new run. None of that is built.
async fn refuse_other_contexts(
    send: &Send<'_, '_>,
    delivery: &Delivery,
) -> Result<(), DispatchError> {
    if send.waits_for_transfer(TransferType::MergeBack) {
        return Err(send.unbuilt("Continuing a thread after a merge"));
    }
    if send.waits_for_transfer(TransferType::Fork) {
        return Err(send.unbuilt("Continuing a forked thread"));
    }
    let current = send.current_provider_thread();
    if current.is_some_and(|t| t.provider_instance_id != delivery.selection.instance_id) {
        return Err(send.unbuilt("Continuing a thread on another provider"));
    }
    let records = &send.records;
    let native = current.is_some_and(|thread| thread.native_thread_ref.is_some());
    let completed = { records.runs.iter() }.any(|run| run.status == RunStatus::Completed);
    if value(&records.thread.history_origin) == Some(&HistoryOrigin::V1Import)
        && !send.is_fresh()
        && context_boundary(records) == 0
        && !native
        && !completed
    {
        let filter = RecordFilter {
            turn_item_run_ids: Some(vec![None]),
            ..Default::default()
        };
        let imported = send.read(&[RecordField::TurnItems], filter).await?;
        if !imported.turn_items.is_empty() {
            return Err(send.unbuilt("Continuing imported history"));
        }
    }
    Ok(())
}

/// The thread's model becomes the one the message was sent with.
fn update_selection(send: &mut Send<'_, '_>, selection: &ModelSelection, now: Timestamp) {
    let old = &send.records.thread;
    let same_provider = old.provider_instance_id == selection.instance_id;
    if same_provider && rules::model_selections_equal(&old.model_selection, selection) {
        return;
    }
    let mut thread = old.clone();
    thread.provider_instance_id = selection.instance_id.clone();
    thread.model_selection = selection.clone();
    thread.updated_at = now;
    let thread_id = thread.id.clone();
    let body = if same_provider {
        EventBody::ThreadModelSelectionUpdated(Box::new(thread))
    } else {
        EventBody::ThreadProviderSwitched(Box::new(thread))
    };
    let event = EventDraft::new(thread_id, now, body);
    send.cx.emit(event.instance(selection.instance_id.clone()));
}

/// A provider with one conversation per session would keep the old one alive
/// after a fresh start. Refuses when that would end background work.
async fn sessions_to_detach(
    send: &Send<'_, '_>,
    current: Option<&ProviderThread>,
) -> Result<Vec<ProviderSession>, DispatchError> {
    if !send.is_fresh() {
        return Ok(Vec::new());
    }
    let sessions = &send.records.provider_sessions;
    let mut detach = Vec::new();
    let released = rules::sessions_released_by_fresh_context(sessions, current);
    for session in rules::unique_sessions(&released) {
        let runtime = match send.services.sessions.get() {
            Some(sessions) => sessions.get(&session.id).await,
            None => None,
        };
        let busy = match runtime {
            Some(runtime) => runtime.has_background_work(None).await,
            None => false,
        };
        if !busy {
            detach.push(session.clone());
        } else if value(&send.message.scheduled_task_id).is_none() {
            return Err(send.fail(
                "The current session is still running background agents or commands, and a fresh session would end them. Wait for them to finish, or press Stop, then send the message again.",
            ));
        }
        // A schedule has nobody to wait or press Stop: its session stays.
    }
    Ok(detach)
}

fn detach_session(send: &mut Send<'_, '_>, session: &ProviderSession, now: Timestamp) {
    let reason = rules::FRESH_CONTEXT_DETACH_REASON.to_owned();
    let body = EventBody::ProviderSessionDetached(Box::new(SessionDetached {
        provider_session_id: session.id.clone(),
        detached_at: now,
        reason: Some(Some(reason.clone())),
    }));
    let event = EventDraft::new(send.message.thread_id.clone(), now, body);
    let mut event = event.instance(session.provider_instance_id.clone());
    event.driver = Some(session.driver.clone());
    send.cx.emit(event);
    let request = EffectRequest::SessionDetach {
        provider_session_id: session.id.clone(),
        detail: Some(reason),
        revoke_mcp_credential: None,
        handoff_provider_thread: None,
        handoff_run_id: None,
    };
    let what = format!("provider-session.detach:{}", session.id);
    send.cx.effect(send.command, &what, request);
}

/// One session for all threads of an instance, or one of its own
/// (`providerSessionIdFor`).
async fn new_session_id(
    send: &Send<'_, '_>,
    adapter: &std::sync::Arc<dyn ProviderAdapter>,
    instance: &ProviderInstanceId,
) -> Result<ProviderSessionId, DispatchError> {
    let sessions = send.capabilities(adapter).await?.sessions;
    if sessions.supports_multiple_provider_threads_per_session {
        return Ok(derive::provider_session(instance));
    }
    let uuid = send.cx.env.uuids.v4();
    let id = talia_prims::ids::provider_session(
        instance.as_str(),
        send.message.thread_id.as_str(),
        &uuid,
    );
    ProviderSessionId::new(id).map_err(|error| failed(send.cx, send.command, error))
}

/// A rewind works on the provider thread the thread is on
/// (`ensureProviderCanChange`).
async fn refuse_during_rewind(
    send: &Send<'_, '_>,
    next: &ProviderThread,
) -> Result<(), DispatchError> {
    let thread = &send.records.thread;
    let changes = Some(&next.id) != thread.active_provider_thread_id.as_ref()
        || next.provider_instance_id != thread.model_selection.instance_id;
    let Some(rollback) = value(&thread.rollback_request_id).filter(|_| changes) else {
        return Ok(());
    };
    let rewinding = send.cx.reads.command_has_unsettled_effects(rollback).await;
    if rewinding.map_err(|error| failed(send.cx, send.command, error))? {
        return Err(send.fail("Wait for the thread to finish rewinding before changing providers."));
    }
    Ok(())
}

/// A follow-up that a delegated task's agent sends continues the work that
/// started with the last run (`wakeWorkStartedAt`).
fn wake_work_started_at(send: &Send<'_, '_>) -> Option<Option<Timestamp>> {
    let message = send.message;
    let sender = value(&message.sender_thread_id)?;
    let from_task = message.created_by == Actor::Agent
        && message.creation_source == CreationSource::Mcp
        && send.records.subagents.iter().any(|subagent| {
            subagent.origin == Origin::AppOwned && subagent.child_thread_id.as_ref() == Some(sender)
        });
    if !from_task {
        return None;
    }
    let started = |run: &&Run| run.started_at.map(|at| (at.epoch_millis(), run.ordinal));
    let previous = { send.records.runs.iter() }
        .filter(|run| run.started_at.is_some())
        .max_by_key(started)?;
    let work_started = value(&previous.work_started_at).copied();
    Some(work_started.or(previous.started_at))
}

/// Upstream's `nextTurnItemOrdinal`.
async fn next_item_ordinal(send: &Send<'_, '_>) -> Result<u64, DispatchError> {
    let thread_id = &send.message.thread_id;
    let stored = match send.created_here {
        true => 1,
        false => { send.cx.reads.next_turn_item_ordinal(thread_id).await }
            .map_err(|error| projection(thread_id, error))?,
    };
    let loaded = send
        .records
        .turn_items
        .iter()
        .filter_map(|item| match item {
            TurnItem::UserMessage(item) => Some(item.ordinal + 1),
            TurnItem::Error(item) => Some(item.ordinal + 1),
            _ => None,
        });
    Ok(loaded.max().unwrap_or(0).max(stored))
}

/// The failure that ended a run, of its root node (`latestRootProviderFailure`).
pub(crate) fn latest_root_failure<'a>(
    run: &Run,
    items: &'a [TurnItem],
) -> Option<&'a ProviderFailure> {
    if run.status != RunStatus::Failed {
        return None;
    }
    let errors = items.iter().filter_map(|item| match item {
        TurnItem::Error(item) => Some(item.as_ref()),
        _ => None,
    });
    errors
        .filter(|item| {
            item.status == ItemStatus::Failed
                && item.run_id.as_ref() == Some(&run.id)
                && item.node_id == run.root_node_id
        })
        .max_by_key(|item| {
            (
                item.updated_at.epoch_millis(),
                item.ordinal,
                item.id.as_str(),
            )
        })
        .map(|item| &item.failure)
}

fn resumed() -> Option<Notification> {
    Some(Notification {
        source: Source::System(System {
            kind: Default::default(),
            launched_thread_id: None,
        }),
        source_run_id: None,
        outcome: Outcome::Updated,
        summary: "Resumed thread".to_owned().try_into().ok()?,
        detail: None,
    })
}

/// The message as the timeline shows it, or the notice of a resumed run
/// (`notificationTurnItem`).
fn prompt_item(
    send: &Send<'_, '_>,
    new: &NewRun<'_>,
    provider_thread_id: &ProviderThreadId,
    ordinal: u64,
) -> TurnItem {
    let sent = new.message;
    let id = derive::user_turn_item(&sent.message_id);
    if let Some(notice) = new.notification.clone() {
        return TurnItem::Notification(Box::new(NotificationItem {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id,
            thread_id: sent.thread_id.clone(),
            run_id: Some(new.run_id.clone()),
            node_id: Some(new.root_node_id.clone()),
            provider_thread_id: Some(provider_thread_id.clone()),
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: ItemStatus::Completed,
            title: None,
            started_at: Some(new.now),
            completed_at: Some(new.now),
            updated_at: new.now,
            r#type: Default::default(),
            source: notice.source,
            source_run_id: notice.source_run_id,
            outcome: notice.outcome,
            summary: notice.summary,
            detail: notice.detail,
            detail_truncated: None,
        }));
    }
    TurnItem::UserMessage(Box::new(UserMessage {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id,
        thread_id: sent.thread_id.clone(),
        run_id: Some(new.run_id.clone()),
        node_id: Some(new.root_node_id.clone()),
        provider_thread_id: Some(provider_thread_id.clone()),
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal,
        status: ItemStatus::Completed,
        title: None,
        started_at: Some(new.now),
        completed_at: Some(new.now),
        updated_at: new.now,
        created_by: sent.created_by,
        creation_source: sent.creation_source,
        r#type: Default::default(),
        message_id: sent.message_id.clone(),
        scheduled_task_id: optional(&sent.scheduled_task_id),
        sender_thread_id: optional(&sent.sender_thread_id),
        linked_sender: optional(&sent.linked_sender),
        idle_compaction: optional(&sent.idle_compaction),
        workflow_script: None,
        fresh_context: new.is_fresh().then_some(Some(true)),
        input_intent: InputIntent::TurnStart,
        text: new.text.clone(),
        text_omitted: None,
        context: optional(&sent.context),
        attachments: sent.attachments.clone(),
        model_switch: model_switch_since(&send.records, &new.selection).map(Some),
    }))
}

fn preparation_item(
    new: &NewRun<'_>,
    id: TurnItemId,
    provider_thread_id: &ProviderThreadId,
    ordinal: u64,
) -> TurnItem {
    TurnItem::CommandExecution(Box::new(CommandExecution {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id,
        thread_id: new.message.thread_id.clone(),
        run_id: Some(new.run_id.clone()),
        node_id: Some(new.root_node_id.clone()),
        provider_thread_id: Some(provider_thread_id.clone()),
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal,
        status: ItemStatus::Running,
        title: Some(PREPARING.to_owned()),
        started_at: Some(new.now),
        completed_at: None,
        updated_at: new.now,
        r#type: Default::default(),
        input: PREPARING.to_owned(),
        description: None,
        output: None,
        output_omitted: None,
        output_indicates_failure: None,
        exit_code: None,
        monitor: None,
        completion_wake: None,
    }))
}
