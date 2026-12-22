//! A message that starts a run on another provider instance than the
//! conversation is on (`Orchestrator.ts:10464-11573`). The run goes on with the
//! native conversation when the instances share it. Otherwise it is told what
//! happened since the target was last here, or everything.

use talia_contracts::OrchestrationV2ProviderThreadStatus as ProviderThreadStatus;
use talia_kernel::{
    DispatchError, EffectRequest, HandoffRun, SwitchHistory, SwitchStart, SwitchTransition,
};
use talia_model::*;
use talia_rules as rules;

use crate::ask;
use crate::dispatch::{Delivery, Send};
use crate::records::NewRun;
use crate::refuse::{handing_over, optional, value};
use crate::start::{
    Left, detach_session, new_session_id, prompt_item, refuse_during_rewind, wake_work_started_at,
};

/// The conversation the thread is on, and what becomes of its sessions.
pub(crate) struct Leaving {
    pub active: ProviderThread,
    pub transition: SwitchTransition,
    pub detach: Vec<ProviderSession>,
}

pub(crate) async fn start(
    mut send: Send<'_, '_>,
    delivery: Delivery,
    leaving: Leaving,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let Leaving {
        active,
        transition,
        detach,
    } = leaving;
    let resumes =
        transition == SwitchTransition::RestartAndResume && active.native_thread_ref.is_some();
    let new = NewRun::of(&send, &delivery, now);
    // This way of starting does not mark a message that names no model.
    let new = NewRun {
        follows_thread_selection: false,
        ..new
    };
    let instance = &new.selection.instance_id;
    let adapter = ask::adapter(send.services, instance).await;
    let adapter = adapter.map_err(|error| send.adapter_error(instance, error))?;
    let target = if resumes {
        Some(&active)
    } else {
        let compactions = send.compactions().await?;
        let retired = rules::provider_threads_retired_by_compaction(&send.records, &compactions);
        let roots = rules::root_provider_threads_for_provider(&send.records, instance, &retired);
        roots.first().copied()
    };
    let session = target.filter(|_| !resumes);
    let session = match session.and_then(|thread| thread.provider_session_id.clone()) {
        Some(session) => session,
        None => new_session_id(&send, &adapter, instance).await?,
    };
    let mut sessions = send.records.provider_sessions.iter();
    let session_cwd = sessions.find(|known| known.id == session);
    let session_cwd = session_cwd.map(|session| session.cwd.as_str());
    let cwd = send.checkpoint_cwd(&new.selection, session_cwd).await?;
    let capabilities = adapter.capabilities().await;
    let capabilities = capabilities.map_err(|error| send.adapter_error(instance, error))?;

    let mut provider_thread = match target {
        Some(thread) => {
            let mut thread = thread.clone();
            thread.provider_instance_id = instance.clone();
            thread.provider_session_id = Some(session);
            thread
        }
        None => new.provider_thread(
            derive::pending_provider_thread(adapter.driver(), &new.attempt_id),
            adapter.driver(),
            Some(session),
            Some(new.ordinal),
        ),
    };
    refuse_during_rewind(&send, &provider_thread).await?;

    let records = &send.records;
    let handoffs = match (send.services.handoffs.get(), resumes) {
        (Some(handoffs), false) => {
            let history = handoffs.switch_history(
                send.cx.reads,
                send.cx.env,
                SwitchHistory {
                    run: HandoffRun {
                        command_id: send.command.command_id(),
                        run_id: &new.run_id,
                        node_id: &new.root_node_id,
                        selection: &new.selection,
                        capabilities: &capabilities,
                        provider_thread_id: &provider_thread.id,
                        created_by: new.message.created_by,
                        now,
                    },
                    records,
                    ordinal: new.ordinal * 100 - 1,
                    active: Some(&active),
                    boundary: rules::context_boundary_ordinal(records),
                    needs_full: provider_thread.native_thread_ref.is_none(),
                    start: SwitchStart::Message { merging: false },
                },
            );
            let history = history.await;
            history.map_err(|error| handing_over(send.cx, send.command, error))?
        }
        _ => Default::default(),
    };
    if provider_thread.status != ProviderThreadStatus::Error {
        provider_thread.status = ProviderThreadStatus::Active;
    }
    provider_thread.first_run_ordinal.get_or_insert(new.ordinal);
    provider_thread.last_run_ordinal = Some(new.ordinal);
    provider_thread.updated_at = now;
    let told = { handoffs.switch.iter() }.map(|switch| &switch.handoff);
    let told = told.chain(handoffs.imported.iter().map(|(handoff, _)| handoff));
    let ids = told.map(|handoff| handoff.id.clone());
    provider_thread.handoff_ids.extend(ids);

    let scope = new.checkpoint_scope(&provider_thread.id, cwd);
    let mut run = new.run(&provider_thread.id);
    run.delegated_task_id = delivery.continued_task.map(Some);
    run.work_started_at = wake_work_started_at(&send);
    run.context_handoff_id = handoffs.active().map(|(handoff, _)| handoff.id.clone());
    if let Some(source) = value(&new.message.manual_continuation_of_run_id) {
        let source = records.runs.iter().find(|run| &run.id == source);
        run.output_schema = source.and_then(|run| optional(&run.output_schema));
    }
    let tasks = send.wake_tasks().await?;
    let mut prompt = prompt_item(&send, &new, &provider_thread.id, new.ordinal * 100, &tasks);
    if run.context_handoff_id.is_some()
        && let TurnItem::UserMessage(item) = &mut prompt
    {
        // The handoff above it says so already.
        item.model_switch = None;
    }

    let cx = &mut *send.cx;
    let provider_thread_id = provider_thread.id.clone();
    cx.emit(new.draft(EventBody::ProviderThreadUpdated(Box::new(provider_thread))));
    let shown = handoffs.active().map(|(_, item)| item.clone());
    let of_run = |body| new.draft(body).run(new.run_id.clone());
    if let Some((handoff, _)) = handoffs.imported {
        cx.emit(of_run(EventBody::ContextHandoffUpdated(Box::new(handoff))));
    }
    if let Some(switch) = handoffs.switch {
        let transfer = Box::new(switch.transfer);
        cx.emit(of_run(EventBody::ContextTransferCreated(transfer)));
        let handoff = Box::new(switch.handoff);
        cx.emit(of_run(EventBody::ContextHandoffUpdated(handoff)));
    }
    new.emit(cx, EventBody::RunCreated(Box::new(run)));
    let attempt = new.attempt(&provider_thread_id);
    new.emit(cx, EventBody::RunAttemptCreated(Box::new(attempt)));
    let node = new.root_node(&provider_thread_id, scope.as_ref());
    new.emit(cx, EventBody::NodeUpdated(Box::new(node)));
    if let Some(scope) = scope {
        new.emit(cx, EventBody::CheckpointScopeCreated(Box::new(scope)));
    }
    if let Some(item) = shown {
        new.emit(cx, EventBody::TurnItemUpdated(Box::new(item)));
    }
    new.emit(cx, EventBody::MessageUpdated(Box::new(new.message())));
    new.emit(cx, EventBody::TurnItemUpdated(Box::new(prompt)));

    for session in detach {
        let left = match resumes {
            true => Left::Account {
                provider_thread: { active.provider_session_id.as_ref() == Some(&session.id) }
                    .then_some(&active),
                run_id: &new.run_id,
            },
            false => Left::Provider,
        };
        detach_session(&mut send, &session, left, now);
    }
    let what = format!("provider-turn.start:{}", new.run_id);
    let run_id = new.run_id.clone();
    send.cx
        .effect(send.command, &what, EffectRequest::TurnStart { run_id });
    Ok(())
}
