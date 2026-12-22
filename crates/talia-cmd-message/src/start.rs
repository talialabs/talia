//! A message that starts a run now, on the provider the thread is on
//! (`Orchestrator.ts:9958-10463`).

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2ProviderSessionDetached as SessionDetached,
    OrchestrationV2SubagentOrigin as Origin, OrchestrationV2ThreadHistoryOrigin as HistoryOrigin,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
    OrchestrationV2TurnItemCommandExecution as CommandExecution,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemUserMessage as UserMessage,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_kernel::{
    DispatchError, EffectRequest, HandoffRun, ImportedHistory, SwitchPlan, SwitchTransition,
};
use talia_model::*;
use talia_provider::ProviderAdapter;
use talia_rules as rules;

use crate::ask;
use crate::dispatch::{Delivery, Send};
use crate::moved::{self, Before};
use crate::records::NewRun;
use crate::refuse::{failed, handing_over, optional, value};

const PREPARING: &str = "Preparing workspace";

/// `deferred` is set for a run that waits until its workspace is ready, with
/// the way it is prepared.
pub(crate) async fn start(
    mut send: Send<'_, '_>,
    delivery: Delivery,
    deferred: Option<Option<WorkspaceStrategy>>,
) -> Result<(), DispatchError> {
    let waiting = Waiting::of(&send)?;
    let now = send.cx.now();
    let continued = send.current_provider_thread().cloned();
    update_selection(&mut send, &delivery.selection, now);
    let leaves = { continued.as_ref() }
        .filter(|thread| thread.provider_instance_id != delivery.selection.instance_id);
    let switch = match leaves {
        Some(active) => Some(plan_switch(&send, active, &delivery.selection).await?),
        None => None,
    };
    let detach = sessions_to_detach(&send, continued.as_ref(), switch.as_ref()).await?;
    if waiting.is_any() || (!send.is_fresh() && switch.is_some()) {
        if send.is_fresh() {
            return Err(send.fail(match waiting.merge {
                Some(_) => "Send a message without /clear to apply the merged context first.",
                None => "A fresh session can't start while a fork or merge is still being applied.",
            }));
        }
        let from = Before {
            active: continued,
            switch: switch.map(|switch| switch.transition),
            detach,
            waiting,
        };
        return moved::start(send, delivery, from, now).await;
    }

    let message = send.message;
    let new = NewRun::of(&send, &delivery, now);
    let ordinal = new.ordinal;
    let instance = &new.selection.instance_id;
    let adapter = ask::adapter(send.services, instance).await;
    let adapter = adapter.map_err(|error| send.adapter_error(instance, error))?;
    let reused = continued.clone().filter(|_| !send.is_fresh());
    let session = match reused.as_ref().and_then(|t| t.provider_session_id.clone()) {
        Some(session) => session,
        None => new_session_id(&send, &adapter, instance).await?,
    };
    let has_native = { continued.as_ref() }.is_some_and(|t| t.native_thread_ref.is_some());
    let mut provider_thread = match reused {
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
    let imported = match has_native {
        true => None,
        false => imported_history(&send, &new, &adapter, &provider_thread.id).await?,
    };
    let imported_id = imported.as_ref().map(|handoff| &handoff.id);
    provider_thread.handoff_ids =
        rules::append_context_handoff_id(&provider_thread.handoff_ids, imported_id);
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
    run.context_handoff_id = imported_id.cloned();
    if let Some(strategy) = &deferred {
        run.status = RunStatus::Preparing;
        run.workspace_preparation = strategy.clone().map(Some);
    }
    // A run that continues one cut short still owes that run's result.
    let continued = value(&message.usage_limit_continuation_of_run_id)
        .or_else(|| value(&message.manual_continuation_of_run_id));
    if let Some(source) = continued {
        let source = send.records.runs.iter().find(|run| &run.id == source);
        run.output_schema = source.and_then(|run| optional(&run.output_schema));
    }
    let loaded = &send.records.turn_items;
    let item_ordinal =
        ask::next_item_ordinal(send.cx, &message.thread_id, loaded, send.created_here).await?;
    let tasks = send.wake_tasks().await?;
    let prompt = prompt_item(&send, &new, &provider_thread.id, item_ordinal, &tasks);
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
    if let Some(handoff) = imported {
        let body = EventBody::ContextHandoffUpdated(Box::new(handoff));
        cx.emit(new.draft(body).run(new.run_id.clone()));
    }
    new.emit(cx, EventBody::RunCreated(Box::new(run)));
    if let Some(transfer) = &waiting.superseded_fork {
        let (run_id, instance) = (new.run_id.clone(), instance.clone());
        let event = rules::fork_transfer_superseded_event(transfer, run_id, instance, now);
        cx.emit(event);
    }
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
        detach_session(&mut send, &old, Left::Fresh, now);
    }
    if deferred.is_none() {
        let what = format!("provider-turn.start:{}", new.run_id);
        let run_id = new.run_id.clone();
        send.cx
            .effect(send.command, &what, EffectRequest::TurnStart { run_id });
    }
    Ok(())
}

/// What other threads left for this thread's next run.
#[derive(Default)]
pub(crate) struct Waiting {
    /// The thread is a fork that has not started yet.
    pub fork: Option<ContextTransfer>,
    /// A fork was merged back into it.
    pub merge: Option<ContextTransfer>,
    /// Earlier merges of the same fork.
    pub superseded_merges: Vec<ContextTransfer>,
    /// A fork's history that a fresh start does without.
    superseded_fork: Option<ContextTransfer>,
}

impl Waiting {
    fn of(send: &Send<'_, '_>) -> Result<Self, DispatchError> {
        let fork = rules::pending_fork_transfer(&send.records).cloned();
        let merges = rules::pending_merge_back_transfers(&send.records);
        let from_two = { merges.iter() }
            .any(|transfer| transfer.source_thread_id != merges[0].source_thread_id);
        if from_two {
            return Err(send.fail(format!(
                "Thread {} has pending merge-back transfers from multiple forks.",
                send.message.thread_id
            )));
        }
        let merge = rules::latest_context_transfer(&merges).cloned();
        let earlier = merges.into_iter();
        let earlier = earlier.filter(|t| Some(&t.id) != merge.as_ref().map(|merge| &merge.id));
        let superseded_merges = earlier.cloned().collect();
        // A scheduled fresh run is a side conversation; the thread's own next
        // run still wants the fork's context.
        let drops_fork = send.is_fresh() && value(&send.message.scheduled_task_id).is_none();
        let (fork, superseded_fork) = match drops_fork {
            true => (None, fork),
            false => (fork, None),
        };
        Ok(Self {
            fork,
            merge,
            superseded_merges,
            superseded_fork,
        })
    }

    fn is_any(&self) -> bool {
        self.fork.is_some() || self.merge.is_some()
    }
}

/// The selection may have moved ahead of the conversation, so the switch is
/// planned from the instance that holds it.
async fn plan_switch(
    send: &Send<'_, '_>,
    active: &ProviderThread,
    target: &ModelSelection,
) -> Result<SwitchPlan, DispatchError> {
    let Some(handoffs) = send.services.handoffs.get() else {
        return Err(send.unbuilt("Continuing a thread on another provider"));
    };
    let current = ModelSelection {
        instance_id: active.provider_instance_id.clone(),
        ..send.records.thread.model_selection.clone()
    };
    let plan = handoffs.plan_switch(&send.records, &current, target).await;
    plan.map_err(|error| send.cx.fail(send.command, error))
}

/// What an imported thread held, for the first run that is told of it.
async fn imported_history(
    send: &Send<'_, '_>,
    new: &NewRun<'_>,
    adapter: &Arc<dyn ProviderAdapter>,
    provider_thread_id: &ProviderThreadId,
) -> Result<Option<ContextHandoff>, DispatchError> {
    let (records, instance) = (&send.records, &new.selection.instance_id);
    let completed = { records.runs.iter() }.any(|run| run.status == RunStatus::Completed);
    if value(&records.thread.history_origin) != Some(&HistoryOrigin::V1Import) || completed {
        return Ok(None);
    }
    let Some(handoffs) = send.services.handoffs.get() else {
        return Err(send.unbuilt("Continuing imported history"));
    };
    let capabilities = adapter.capabilities().await;
    let capabilities = capabilities.map_err(|error| send.adapter_error(instance, error))?;
    let input = ImportedHistory {
        run: HandoffRun {
            command_id: send.command.command_id(),
            run_id: &new.run_id,
            node_id: &new.root_node_id,
            selection: &new.selection,
            capabilities: &capabilities,
            provider_thread_id,
            created_by: new.message.created_by,
            now: new.now,
        },
        thread: &records.thread,
        boundary: match send.is_fresh() {
            true => new.ordinal,
            false => rules::context_boundary_ordinal(records),
        },
    };
    let history = handoffs.imported_history(send.cx.reads, send.cx.env, input);
    let history = history.await;
    history.map_err(|error| handing_over(send.cx, send.command, error))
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

/// The sessions this start ends: those a switch replaces, and after a fresh
/// start the old one of a provider with one conversation per session. Refuses
/// when that would end background work.
async fn sessions_to_detach(
    send: &Send<'_, '_>,
    current: Option<&ProviderThread>,
    switch: Option<&SwitchPlan>,
) -> Result<Vec<ProviderSession>, DispatchError> {
    let sessions = &send.records.provider_sessions;
    let releases = |session: &&ProviderSession| {
        switch.is_some_and(|switch| switch.releases.contains(&session.id))
    };
    let mut released: Vec<&ProviderSession> = sessions.iter().filter(releases).collect();
    if send.is_fresh() {
        released.extend(rules::sessions_released_by_fresh_context(sessions, current));
    }
    let mut detach = Vec::new();
    for session in rules::unique_sessions(&released) {
        let runtime = match send.services.sessions.get() {
            Some(sessions) => sessions.get(&session.id).await,
            None => None,
        };
        let busy = match runtime {
            Some(runtime) => runtime.has_background_work(None).await,
            None => false,
        };
        let restarts = switch.map(|switch| switch.transition);
        let restarts = restarts == Some(SwitchTransition::RestartAndResume);
        if !busy {
            detach.push(session.clone());
        } else if send.is_fresh() && value(&send.message.scheduled_task_id).is_none() {
            return Err(send.fail(
                "The current session is still running background agents or commands, and a fresh session would end them. Wait for them to finish, or press Stop, then send the message again.",
            ));
        } else if !send.is_fresh() && restarts {
            return Err(send.fail(
                "The previous provider is still running background agents or commands, and switching would end them. Wait for them to finish, or press Stop, then send the message again.",
            ));
        }
        // A schedule has nobody to wait or press Stop, and a handoff starts a
        // session of its own: the busy one stays.
    }
    Ok(detach)
}

/// Why a session is let go.
pub(crate) enum Left<'a> {
    Fresh,
    /// The conversation goes on elsewhere.
    Provider,
    /// Another account takes over the native conversation, this one when it is
    /// the session's own.
    Account {
        provider_thread: Option<&'a ProviderThread>,
        run_id: &'a RunId,
    },
}

pub(crate) fn detach_session(
    send: &mut Send<'_, '_>,
    session: &ProviderSession,
    left: Left<'_>,
    now: Timestamp,
) {
    let (reason, taken) = match left {
        Left::Fresh => (rules::FRESH_CONTEXT_DETACH_REASON, None),
        Left::Provider => ("Provider or model selection changed.", None),
        Left::Account {
            provider_thread,
            run_id,
        } => (
            "Provider account changed; continuing the native thread.",
            provider_thread.map(|thread| (thread, run_id)),
        ),
    };
    let body = EventBody::ProviderSessionDetached(Box::new(SessionDetached {
        provider_session_id: session.id.clone(),
        detached_at: now,
        reason: Some(Some(reason.to_owned())),
    }));
    let event = EventDraft::new(send.message.thread_id.clone(), now, body);
    let mut event = event.instance(session.provider_instance_id.clone());
    event.driver = Some(session.driver.clone());
    send.cx.emit(event);
    let request = EffectRequest::SessionDetach {
        provider_session_id: session.id.clone(),
        detail: Some(reason.to_owned()),
        revoke_mcp_credential: None,
        handoff_provider_thread: taken.map(|(thread, _)| Box::new(thread.clone())),
        handoff_run_id: taken.map(|(_, run_id)| run_id.clone()),
    };
    let what = format!("provider-session.detach:{}", session.id);
    send.cx.effect(send.command, &what, request);
}

/// One session for all threads of an instance, or one of its own
/// (`providerSessionIdFor`).
pub(crate) async fn new_session_id(
    send: &Send<'_, '_>,
    adapter: &Arc<dyn ProviderAdapter>,
    instance: &ProviderInstanceId,
) -> Result<ProviderSessionId, DispatchError> {
    let capabilities = send.capabilities(adapter).await?;
    ask::new_session_id(send.cx, send.command, &capabilities, instance)
}

/// A rewind works on the provider thread the thread is on
/// (`ensureProviderCanChange`).
pub(crate) async fn refuse_during_rewind(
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

/// A task's result and a follow-up that its agent sends continue the work that
/// started with the last run (`wakeWorkStartedAt`).
pub(crate) fn wake_work_started_at(send: &Send<'_, '_>) -> Option<Option<Timestamp>> {
    let message = send.message;
    let sender = value(&message.sender_thread_id);
    let from_task = message.created_by == Actor::Agent
        && message.creation_source == CreationSource::Mcp
        && send.records.subagents.iter().any(|subagent| {
            subagent.origin == Origin::AppOwned
                && sender.is_some()
                && subagent.child_thread_id.as_ref() == sender
        });
    if send.wake.is_none() && send.notification().is_none() && !from_task {
        return None;
    }
    let started = |run: &&Run| run.started_at.map(|at| (at.epoch_millis(), run.ordinal));
    let previous = { send.records.runs.iter() }
        .filter(|run| run.started_at.is_some())
        .max_by_key(started)?;
    let work_started = value(&previous.work_started_at).copied();
    Some(work_started.or(previous.started_at))
}

/// The message as the timeline shows it, or the notice of a resumed run
/// (`notificationTurnItem`).
pub(crate) fn prompt_item(
    send: &Send<'_, '_>,
    new: &NewRun<'_>,
    provider_thread_id: &ProviderThreadId,
    ordinal: u64,
    tasks: &[Subagent],
) -> TurnItem {
    let sent = new.message;
    let id = derive::user_turn_item(&sent.message_id);
    let item = UserMessage {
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
        model_switch: rules::model_switch_since(&send.records, &new.selection, None).map(Some),
    };
    rules::notification_turn_item(item, &new.message(), tasks)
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
