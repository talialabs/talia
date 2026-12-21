//! What Stop does besides ending the turn: the queue is held, limit recovery
//! and pull request watches end, and open cards close (`holdStoppedThread`,
//! `Orchestrator.ts:15796-15947`).

use talia_contracts::{
    OrchestrationV2CommandQueuedRunCancel as QueuedRunCancel,
    OrchestrationV2LimitRecovery as LimitRecovery, OrchestrationV2LinkRequestStatus as LinkStatus,
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2SecretRequestStatus as SecretStatus,
    OrchestrationV2TurnItemRunInterruptRequest as InterruptRequest,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules::{
    TurnItemFields, is_buffered_provider_notification, latest_executed_run,
    latest_root_provider_failure, usage_limit_continuation_chain, usage_limit_recovery_reset_at,
};

use crate::Services;
use crate::support::*;

pub(crate) const STOPPED_BY_USER: &str = "Stopped by user";

/// Holds the thread's queue and ends what could start a run after Stop.
/// `records` needs the thread, its runs and its subagents.
pub(crate) async fn hold_stopped_thread(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
    reason: Option<&str>,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let thread = end_limit_recovery(cx, command, records, now).await?;
    let queued: Vec<&Run> = (records.runs.iter())
        .filter(|run| run.status == RunStatus::Queued)
        .collect();
    let mut buffered = Vec::new();
    if !queued.is_empty() {
        let filter = RecordFilter {
            message_ids: Some(
                queued
                    .iter()
                    .map(|run| run.user_message_id.clone())
                    .collect(),
            ),
            ..RecordFilter::default()
        };
        let messages = cx.records(&thread.id, &[RecordField::Messages], filter);
        buffered = (messages.await?.messages.iter())
            .filter(|message| is_buffered_provider_notification(message))
            .map(|message| message.id.clone())
            .collect();
    }
    for run in &records.runs {
        // A resumed queue can have a lower ordinal than a pending continuation
        // source. Stop must reach those sources too.
        let continuation = run.status == RunStatus::Cancelled
            || (run.status == RunStatus::Failed && run.restart_continuation_of_run_id.is_some());
        if continuation {
            let effect = format!("effect:restart-continuation:{}", run.id);
            let pending = cx.reads.effect_is_unsettled(&effect).await;
            if pending.map_err(|error| projection(&thread.id, error))? {
                mark_stopped_run(cx, command, run, reason, false, now).await?;
            }
        }
        if run.status != RunStatus::Queued {
            continue;
        }
        if buffered.contains(&run.user_message_id) {
            // A wake the agent raised itself is dropped, not held.
            let cancel = ClientCommand::QueuedRunCancel(QueuedRunCancel {
                r#type: Default::default(),
                command_id: command.command_id().clone(),
                thread_id: thread.id.clone(),
                run_id: run.id.clone(),
            });
            cx.nested(&Command::from(cancel)).await?;
            continue;
        }
        if run.queue_held == Some(Some(true)) {
            continue;
        }
        let mut held = run.clone();
        held.queue_held = Some(Some(true));
        let scope = Scope::new(thread.id.clone(), now)
            .run(Some(&run.id))
            .instance(Some(&run.provider_instance_id));
        scope.emit(cx, EventBody::RunUpdated(Box::new(held)));
    }
    end_pull_request_watches(cx, &thread, now);
    if let Some(delegation) = services.delegation.get() {
        delegation.parent_stopped(cx, command).await?;
    }
    close_link_requests(cx, command, &thread.id, now).await
}

/// A usage limit must not resume a thread the user stopped. Returns the thread
/// as this plan leaves it.
async fn end_limit_recovery(
    cx: &mut Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
    now: Timestamp,
) -> Result<Thread, DispatchError> {
    let mut thread = records.thread.clone();
    let stored = value(&thread.limit_recovery).cloned();
    let mut recovery = stored.clone();
    if let Some(latest) = latest_executed_run(&records.runs)
        && latest.status == RunStatus::Failed
    {
        // A refused continuation's retry reads the failures of the runs it
        // continued.
        let chain = usage_limit_continuation_chain(latest, &records.runs);
        let filter = RecordFilter {
            turn_item_types: Some(vec!["error"]),
            turn_item_run_ids: Some(chain.iter().map(|run| Some(run.id.clone())).collect()),
            ..RecordFilter::default()
        };
        let items = cx.records(&thread.id, &[RecordField::TurnItems], filter);
        let items = items.await?.turn_items;
        let failure = latest_root_provider_failure(Some(latest), &items);
        let reset_at =
            usage_limit_recovery_reset_at(Some(latest), &records.runs, &items).or_else(|| {
                failure
                    .filter(|failure| failure.class == FailureClass::UsageLimit)
                    .and_then(|failure| value(&failure.reset_at).cloned())
            });
        if let Some(reset_at) = reset_at
            && Timestamp::parse(&reset_at).is_ok()
            && recovery
                .as_ref()
                .is_none_or(|found| found.run_id != latest.id || found.reset_at != reset_at)
        {
            recovery = Some(LimitRecovery {
                request_id: None,
                run_id: latest.id.clone(),
                reset_at,
                auto_resume: false,
                snooze: Some(Some(false)),
            });
        }
    }
    if let Some(mut recovery) = recovery
        && (stored.as_ref() != Some(&recovery) || recovery.auto_resume)
    {
        recovery.auto_resume = false;
        recovery.request_id = Some(Some(command.command_id().clone()));
        thread.limit_recovery = Some(Some(recovery));
        thread.updated_at = now;
        let scope = Scope::new(thread.id.clone(), now);
        scope.emit(
            cx,
            EventBody::ThreadMetadataUpdated(Box::new(thread.clone())),
        );
    }
    Ok(thread)
}

fn end_pull_request_watches(cx: &mut Decide<'_>, thread: &Thread, now: Timestamp) {
    let watched = |thread: &Thread| {
        let links = value(&thread.pull_requests);
        links.is_some_and(|links| links.iter().any(|link| value(&link.watch).is_some()))
    };
    if !watched(thread) {
        return;
    }
    let mut synced = thread.clone();
    if let Some(Some(links)) = &mut synced.pull_requests {
        for link in links {
            let Some(mut watch) = value(&link.watch).cloned() else {
                continue;
            };
            watch.stopped_at = Some(Some(now.to_string()));
            link.watch = None;
            link.ended_watch = Some(Some(watch));
        }
    }
    let scope = Scope::new(thread.id.clone(), now).instance(Some(&thread.provider_instance_id));
    scope.emit(cx, EventBody::ThreadPullRequestSynced(Box::new(synced)));
}

async fn close_link_requests(
    cx: &mut Decide<'_>,
    command: &Command,
    thread_id: &ThreadId,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(vec!["link_request"]),
        turn_item_statuses: Some(vec!["waiting"]),
        message_roles: Some(Vec::new()),
        ..RecordFilter::default()
    };
    let cards = cx.records(command.thread_id(), &[RecordField::TurnItems], filter);
    for item in cards.await?.turn_items {
        let TurnItem::LinkRequest(card) = &item else {
            continue;
        };
        if card.link_status != LinkStatus::Pending {
            continue;
        }
        let scope = Scope::new(thread_id.clone(), now)
            .run(item.run_id())
            .node(item.node_id());
        let mut closed = close(&item, ItemStatus::Cancelled, now);
        if let TurnItem::LinkRequest(card) = &mut closed {
            card.link_status = LinkStatus::Cancelled;
        }
        scope.item(cx, closed);
    }
    Ok(())
}

/// Cancels the secret cards of a stopped run (`dismissPendingSecretRequests`).
pub(crate) async fn dismiss_secret_requests(
    cx: &mut Decide<'_>,
    command: &Command,
    run: &Run,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(vec!["secret_request"]),
        turn_item_run_id: Some(run.id.clone()),
        turn_item_statuses: Some(vec!["waiting"]),
        ..RecordFilter::default()
    };
    let cards = cx.records(command.thread_id(), &[RecordField::TurnItems], filter);
    for item in cards.await?.turn_items {
        let TurnItem::SecretRequest(card) = &item else {
            continue;
        };
        if card.secret_status != SecretStatus::Pending {
            continue;
        }
        let scope = Scope::new(command.thread_id().clone(), now)
            .run(Some(&run.id))
            .node(item.node_id())
            .instance(Some(&run.provider_instance_id));
        let mut closed = close(&item, ItemStatus::Cancelled, now);
        if let TurnItem::SecretRequest(card) = &mut closed {
            card.secret_status = SecretStatus::Cancelled;
        }
        scope.item(cx, closed);
    }
    Ok(())
}

/// The card that records a Stop (`run_interrupt_request`).
#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub run: &'a Run,
    pub root: &'a NodeId,
    pub provider_thread: &'a ProviderThreadId,
    pub provider_turn: Option<&'a ProviderTurnId>,
    pub reason: Option<&'a str>,
}

impl Request<'_> {
    pub fn item(&self, thread_id: &ThreadId, ordinal: u64, now: Timestamp) -> TurnItem {
        TurnItem::RunInterruptRequest(Box::new(InterruptRequest {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: derive::run_signal_turn_item(&self.run.id, "interrupt-request"),
            thread_id: thread_id.clone(),
            run_id: Some(self.run.id.clone()),
            node_id: Some(self.root.clone()),
            provider_thread_id: Some(self.provider_thread.clone()),
            provider_turn_id: self.provider_turn.cloned(),
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: ItemStatus::Completed,
            title: Some("Interrupt requested".to_owned()),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: Default::default(),
            message: self.reason.unwrap_or(STOPPED_BY_USER).to_owned(),
            unresponsive_at: None,
        }))
    }
}

/// Records a Stop on a run that has no turn to interrupt (`markStoppedRun`), so
/// nothing retries it.
pub(crate) async fn mark_stopped_run(
    cx: &mut Decide<'_>,
    command: &Command,
    run: &Run,
    reason: Option<&str>,
    cleanup: bool,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let (Some(root), Some(provider_thread)) = (&run.root_node_id, &run.provider_thread_id) else {
        return Ok(());
    };
    let marked = planned_items(cx).any(|item| {
        item.run_id() == Some(&run.id) && matches!(item, TurnItem::RunInterruptRequest(_))
    });
    if marked || has_interrupt_request(cx, command.thread_id(), &run.id).await? {
        return Ok(());
    }
    let ordinal = next_ordinal(cx, command.thread_id(), planned_items(cx)).await?;
    let request = Request {
        run,
        root,
        provider_thread,
        provider_turn: None,
        reason,
    };
    let item = request.item(command.thread_id(), ordinal, now);
    let scope = Scope::of_run(command, run, root, now);
    scope.item(cx, item);
    if cleanup && let Some(event) = cx.plan.events.last_mut() {
        event.draft.cleanup = true;
    }
    Ok(())
}

/// `hasRunInterruptRequest`: a stored Stop of this run that still applies.
async fn has_interrupt_request(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> Result<bool, DispatchError> {
    let filter = RecordFilter {
        turn_item_types: Some(vec!["run_interrupt_request"]),
        turn_item_run_ids: Some(vec![Some(run_id.clone())]),
        ..RecordFilter::default()
    };
    let stored = cx.records(thread_id, &[RecordField::TurnItems], filter);
    let items = stored.await?.turn_items;
    Ok(items
        .iter()
        .any(|item| item.status() != ItemStatus::Cancelled))
}
