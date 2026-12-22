//! A message that starts a run whose agent does not simply go on: on another
//! provider instance than the conversation is on, the first one in a forked
//! thread, or the first one after a fork was merged back
//! (`Orchestrator.ts:10464-11573`). The agent goes on with a native conversation
//! where it can, or copies one. Otherwise it is told what it missed.

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2ContextTransferResolution as Resolution,
    OrchestrationV2ContextTransferResolutionVariant0 as NativeFork,
    OrchestrationV2ContextTransferResolutionVariant1 as Portable,
    OrchestrationV2ContextTransferResolutionVariant3 as ForkDelta,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ProviderThreadForkedFrom as ForkedFrom,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
};
use talia_kernel::{
    ContextHandoffs, DispatchError, EffectRequest, ForkHandoffs, ForkHistory, ForkPlan, ForkStart,
    ForkWay, HandoffRun, MergeHandoff, MergeHistory, SwitchHandoffs, SwitchHistory, SwitchStart,
    SwitchTransition,
};
use talia_model::*;
use talia_rules as rules;
use talia_rules::handoff::Shown;

use crate::ask;
use crate::dispatch::{Delivery, Send};
use crate::records::NewRun;
use crate::refuse::{handing_over, optional, value};
use crate::start::{
    Left, Waiting, detach_session, new_session_id, prompt_item, refuse_during_rewind,
    wake_work_started_at,
};

/// What the thread is on before the run.
pub(crate) struct Before {
    /// The provider thread the conversation is on, if it started.
    pub active: Option<ProviderThread>,
    /// Set when that is on another provider instance than the run.
    pub switch: Option<SwitchTransition>,
    pub detach: Vec<ProviderSession>,
    pub waiting: Waiting,
}

pub(crate) async fn start(
    mut send: Send<'_, '_>,
    delivery: Delivery,
    before: Before,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let Before {
        active,
        switch,
        detach,
        waiting,
    } = before;
    let resumes = switch == Some(SwitchTransition::RestartAndResume) && { active.as_ref() }
        .is_some_and(|active| active.native_thread_ref.is_some());
    let told_of_switch = switch.is_some() && !resumes;
    let new = NewRun::of(&send, &delivery, now);
    // This way of starting does not mark a message that names no model.
    let new = NewRun {
        follows_thread_selection: false,
        ..new
    };
    let Some(handoffs) = send.services.handoffs.get() else {
        return Err(send.unbuilt(match (&waiting.fork, &waiting.merge) {
            (_, Some(_)) => "Continuing a thread after a merge",
            _ => "Continuing a forked thread",
        }));
    };
    let instance = &new.selection.instance_id;
    let adapter = ask::adapter(send.services, instance).await;
    let adapter = adapter.map_err(|error| send.adapter_error(instance, error))?;
    let target = if told_of_switch {
        let compactions = send.compactions().await?;
        let retired = rules::provider_threads_retired_by_compaction(&send.records, &compactions);
        let roots = rules::root_provider_threads_for_provider(&send.records, instance, &retired);
        roots.first().copied()
    } else {
        active.as_ref()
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

    let fork = match &waiting.fork {
        None => None,
        Some(transfer) => {
            let fork = ForkStart {
                command_id: send.command.command_id(),
                thread: &send.records.thread,
                transfer,
                selection: &new.selection,
                capabilities: &capabilities,
            };
            let plan = handoffs.plan_fork(send.cx.reads, fork).await;
            Some(plan.map_err(|error| handing_over(send.cx, send.command, error))?)
        }
    };
    let mut provider_thread = match target {
        Some(thread) => {
            let mut thread = thread.clone();
            thread.provider_instance_id = instance.clone();
            thread.provider_session_id = Some(session);
            thread
        }
        None => {
            let mut thread = new.provider_thread(
                derive::pending_provider_thread(adapter.driver(), &new.attempt_id),
                adapter.driver(),
                Some(session),
                Some(new.ordinal),
            );
            thread.forked_from = fork.as_ref().and_then(native_source);
            thread
        }
    };
    refuse_during_rewind(&send, &provider_thread).await?;

    let told = Told {
        handoffs: &handoffs,
        send: &send,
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
    };
    let of_fork = told.of_fork(waiting.fork.as_ref(), fork.as_ref()).await?;
    let of_switch = match told_of_switch {
        false => SwitchHandoffs::default(),
        true => {
            let full = provider_thread.native_thread_ref.is_none();
            let merging = waiting.merge.is_some();
            told.of_switch(&new, active.as_ref(), full, merging).await?
        }
    };
    let of_merge = told.of_merge(waiting.merge.as_ref()).await?;

    if provider_thread.status != ProviderThreadStatus::Error {
        provider_thread.status = ProviderThreadStatus::Active;
    }
    provider_thread.first_run_ordinal.get_or_insert(new.ordinal);
    provider_thread.last_run_ordinal = Some(new.ordinal);
    provider_thread.updated_at = now;
    let ids = [
        of_fork.told.as_ref(),
        of_fork.side_chat.as_ref(),
        of_switch.switch.as_ref().map(|switch| &switch.handoff),
        of_switch.imported.as_ref().map(|(handoff, _)| handoff),
    ];
    let ids = ids.into_iter().flatten().map(|handoff| handoff.id.clone());
    provider_thread.handoff_ids.extend(ids);

    let records = &send.records;
    let shown = shown_handoff(
        records,
        &new,
        fork.as_ref(),
        &of_fork,
        &of_switch,
        &of_merge,
    );
    let scope = new.checkpoint_scope(&provider_thread.id, cwd);
    let mut run = new.run(&provider_thread.id);
    run.delegated_task_id = delivery.continued_task.map(Some);
    run.work_started_at = wake_work_started_at(&send);
    run.context_handoff_id = { of_fork.told.as_ref() }
        .map(|told| told.id.clone())
        .or_else(|| shown.as_ref().map(|(id, _)| id.clone()));
    if let Some(source) = value(&new.message.manual_continuation_of_run_id) {
        let source = records.runs.iter().find(|run| &run.id == source);
        run.output_schema = source.and_then(|run| optional(&run.output_schema));
    }
    let tasks = send.wake_tasks().await?;
    let mut prompt = prompt_item(&send, &new, &provider_thread.id, new.ordinal * 100, &tasks);
    if let TurnItem::UserMessage(item) = &mut prompt {
        // A side chat does not show the turn it was forked from.
        let source = { fork.as_ref() }.and_then(|fork| fork.run.as_ref());
        let source = source.filter(|_| !is_side_chat(&records.thread));
        let source = source.map(|run| &run.model_selection);
        item.model_switch = match run.context_handoff_id {
            // The handoff above it says so already.
            Some(_) => None,
            None => rules::model_switch_since(records, &new.selection, source).map(Some),
        };
    }

    let cx = &mut *send.cx;
    let of_run = |body| new.draft(body).run(new.run_id.clone());
    let updated = |transfer| of_run(EventBody::ContextTransferUpdated(Box::new(transfer)));
    let told = |handoff| of_run(EventBody::ContextHandoffUpdated(Box::new(handoff)));
    // The transfer as this run takes it.
    let taken = |transfer: &ContextTransfer| ContextTransfer {
        target_provider_instance_id: Some(instance.clone()),
        target_run_id: Some(new.run_id.clone()),
        error: None,
        updated_at: now,
        ..transfer.clone()
    };
    let resolved = fork.as_ref().and_then(|plan| match plan.way {
        ForkWay::Native => None,
        ForkWay::Told => of_fork.told.as_ref(),
        ForkWay::Digest => of_fork.side_chat.as_ref(),
    });
    let mut consumed = None;
    if let Some(transfer) = &waiting.fork {
        let mut transfer = taken(transfer);
        transfer.resolution = None;
        let copied = { provider_thread.native_thread_ref.clone() }
            .filter(|_| { fork.as_ref() }.is_some_and(|plan| plan.way == ForkWay::Native));
        if let Some(provider_thread_ref) = copied {
            // An earlier start got as far as the copy.
            consumed = Some(ContextTransfer {
                status: TransferStatus::Consumed,
                resolution: Some(Resolution::Variant0(NativeFork {
                    strategy: Default::default(),
                    provider_thread_ref,
                })),
                consumed_at: Some(now),
                ..transfer.clone()
            });
        }
        if let Some(handoff) = resolved {
            transfer.status = TransferStatus::ResolvedPortable;
            transfer.resolution = Some(Resolution::Variant1(Portable {
                strategy: Default::default(),
                context_handoff_id: handoff.id.clone(),
            }));
            consumed = Some(ContextTransfer {
                status: TransferStatus::Consumed,
                consumed_at: Some(now),
                ..transfer.clone()
            });
        }
        cx.emit(updated(transfer));
    }
    let provider_thread_id = provider_thread.id.clone();
    cx.emit(new.draft(EventBody::ProviderThreadUpdated(Box::new(provider_thread))));
    let imported = of_switch.imported.map(|(handoff, _)| handoff);
    for handoff in [of_fork.told, of_fork.side_chat, imported] {
        if let Some(handoff) = handoff {
            cx.emit(told(handoff));
        }
    }
    if let Some(switch) = of_switch.switch {
        let transfer = Box::new(switch.transfer);
        cx.emit(of_run(EventBody::ContextTransferCreated(transfer)));
        cx.emit(told(switch.handoff));
    }
    if let (Some(merge), Some(transfer)) = (of_merge, &waiting.merge) {
        let context_handoff_id = merge.handoff.id.clone();
        cx.emit(told(merge.handoff));
        for earlier in waiting.superseded_merges {
            cx.emit(updated(ContextTransfer {
                status: TransferStatus::Superseded,
                error: Some(format!(
                    "Superseded by merge-back transfer {}.",
                    transfer.id
                )),
                updated_at: now,
                ..earlier
            }));
        }
        let mut transfer = taken(transfer);
        transfer.status = TransferStatus::Consumed;
        transfer.resolution = Some(Resolution::Variant3(ForkDelta {
            strategy: Default::default(),
            context_handoff_id,
        }));
        transfer.consumed_at = Some(now);
        cx.emit(updated(transfer));
    }
    new.emit(cx, EventBody::RunCreated(Box::new(run)));
    let attempt = new.attempt(&provider_thread_id);
    new.emit(cx, EventBody::RunAttemptCreated(Box::new(attempt)));
    let node = new.root_node(&provider_thread_id, scope.as_ref());
    new.emit(cx, EventBody::NodeUpdated(Box::new(node)));
    if let Some(scope) = scope {
        new.emit(cx, EventBody::CheckpointScopeCreated(Box::new(scope)));
    }
    if let Some((_, item)) = shown {
        new.emit(cx, EventBody::TurnItemUpdated(Box::new(item)));
    }
    new.emit(cx, EventBody::MessageUpdated(Box::new(new.message())));
    new.emit(cx, EventBody::TurnItemUpdated(Box::new(prompt)));
    if let Some(consumed) = consumed {
        cx.emit(updated(consumed));
    }

    for session in detach {
        let left = match &active {
            Some(active) if resumes => Left::Account {
                provider_thread: { active.provider_session_id.as_ref() == Some(&session.id) }
                    .then_some(active),
                run_id: &new.run_id,
            },
            _ => Left::Provider,
        };
        detach_session(&mut send, &session, left, now);
    }
    let what = format!("provider-turn.start:{}", new.run_id);
    let run_id = new.run_id.clone();
    send.cx
        .effect(send.command, &what, EffectRequest::TurnStart { run_id });
    Ok(())
}

fn is_side_chat(thread: &Thread) -> bool {
    value(&thread.lineage.side_chat) == Some(&true)
}

/// Which native turn the agent copies the conversation from.
fn native_source(plan: &ForkPlan) -> Option<ForkedFrom> {
    let source = plan.provider_thread.as_ref();
    let source = source.filter(|_| plan.way == ForkWay::Native)?;
    Some(ForkedFrom {
        provider_thread_id: source.id.clone(),
        provider_turn_id: plan.provider_turn_id.clone().map(Some),
        checkpoint_id: None,
    })
}

/// The one handoff that the timeline shows, with its item.
fn shown_handoff(
    records: &ThreadRecords,
    new: &NewRun<'_>,
    plan: Option<&ForkPlan>,
    fork: &ForkHandoffs,
    switch: &SwitchHandoffs,
    merge: &Option<MergeHandoff>,
) -> Option<(ContextHandoffId, TurnItem)> {
    let item = |title, handoff: &ContextHandoff, source: Option<&Run>| {
        let runs: Vec<&Run> = source.into_iter().collect();
        let shown = Shown {
            title,
            ordinal: new.ordinal * 100 - 1,
            node_id: &new.root_node_id,
            runs: &runs,
            from: None,
            to: &new.selection,
        };
        let item = rules::handoff::handoff_item(handoff, &shown);
        (handoff.id.clone(), item)
    };
    let source = plan.and_then(|plan| plan.run.as_ref());
    // What a side chat was told, a divider in it already says.
    let told = { fork.told.as_ref() }.filter(|_| !is_side_chat(&records.thread));
    if let Some(told) = told {
        return Some(item("Fork context", told, source));
    }
    if let Some(switch) = &switch.switch {
        return Some(match fork.told {
            Some(_) => item("Fork context", &switch.handoff, source),
            None => (switch.handoff.id.clone(), switch.item.clone()),
        });
    }
    if let Some(merge) = merge {
        let source = Some(&merge.source_run);
        return Some(item("Merge-back context", &merge.handoff, source));
    }
    let (handoff, imported) = switch.imported.as_ref()?;
    Some((handoff.id.clone(), imported.clone()))
}

/// Asks what the new run must be told.
struct Told<'a, 'm, 'c> {
    handoffs: &'a Arc<dyn ContextHandoffs>,
    send: &'a Send<'m, 'c>,
    run: HandoffRun<'a>,
}

impl Told<'_, '_, '_> {
    async fn of_fork(
        &self,
        transfer: Option<&ContextTransfer>,
        plan: Option<&ForkPlan>,
    ) -> Result<ForkHandoffs, DispatchError> {
        let (Some(transfer), Some(plan)) = (transfer, plan) else {
            return Ok(ForkHandoffs::default());
        };
        let (cx, run) = (&self.send.cx, self.run);
        let history = ForkHistory {
            run,
            thread: &self.send.records.thread,
            transfer,
            plan,
        };
        let told = self.handoffs.fork_history(cx.reads, cx.env, history).await;
        told.map_err(|error| handing_over(cx, self.send.command, error))
    }

    async fn of_switch(
        &self,
        new: &NewRun<'_>,
        active: Option<&ProviderThread>,
        needs_full: bool,
        merging: bool,
    ) -> Result<SwitchHandoffs, DispatchError> {
        let (cx, run) = (&self.send.cx, self.run);
        let records = &self.send.records;
        let history = SwitchHistory {
            run,
            records,
            ordinal: new.ordinal * 100 - 1,
            active,
            boundary: rules::context_boundary_ordinal(records),
            needs_full,
            start: SwitchStart::Message { merging },
        };
        let told = self
            .handoffs
            .switch_history(cx.reads, cx.env, history)
            .await;
        told.map_err(|error| handing_over(cx, self.send.command, error))
    }

    async fn of_merge(
        &self,
        transfer: Option<&ContextTransfer>,
    ) -> Result<Option<MergeHandoff>, DispatchError> {
        let Some(transfer) = transfer else {
            return Ok(None);
        };
        let (cx, run) = (&self.send.cx, self.run);
        let history = MergeHistory { run, transfer };
        let told = self.handoffs.merge_history(cx.reads, cx.env, history).await;
        told.map(Some)
            .map_err(|error| handing_over(cx, self.send.command, error))
    }
}
