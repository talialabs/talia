//! Which run a restart cut off and would be carried on
//! (`RestartContinuation.ts`, `RestartBackgroundNote.ts:636-693`). talia does
//! not carry runs on yet, but writes the same effects as upstream does, so the
//! handler can be added without a change here.

use talia_kernel::{ReadError, Reads, RecordFilter};
use talia_model::*;
use talia_rules::{latest_provider_turn_for_attempt, never_started, run_ran_after};

use crate::items::{Open, head, is_delegation_item};
use crate::names::*;
use crate::narrow::is_live;
use crate::work::*;

/// `restartContinuationBlocked`: the user put the thread away or has something
/// to answer first.
pub(crate) fn is_blocked(
    records: &ThreadRecords,
    source: &Run,
    now: Timestamp,
    settled: bool,
) -> bool {
    let thread = &records.thread;
    if thread.archived_at.is_some()
        || thread.deleted_at.is_some()
        || thread.settled_override == Some(SettledOverride::Settled)
        || thread.snoozed_until.flatten().is_some_and(|end| end > now)
    {
        return true;
    }
    let attempt = source.active_attempt_id.as_ref();
    let turn = latest_provider_turn_for_attempt(&records.provider_turns, attempt);
    let turn_ended = turn.is_some_and(|turn| {
        matches!(
            turn.status,
            TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Interrupted
        )
    });
    if !settled && turn_ended {
        return true;
    }
    let asks_the_user = records.runtime_requests.iter().any(|request| {
        let of_the_agent = matches!(
            request.kind,
            RequestKind::Variant1(
                OtherRequestKind::DynamicToolCall | OtherRequestKind::AuthRefresh
            )
        );
        let closed_by_restart = matches!(
            request.status,
            RequestStatus::Expired | RequestStatus::Cancelled
        ) && matches!(
            request.response_capability,
            ResponseCapability::NotResumable(_)
        ) && turn
            .is_some_and(|turn| request.provider_turn_id.as_ref() == Some(&turn.id));
        !of_the_agent
            && !matches!(request.response_capability, ResponseCapability::Message(_))
            && (request.status == RequestStatus::Pending || closed_by_restart)
    });
    let asks_for_secret = records.turn_items.iter().any(|item| {
        matches!(item, TurnItem::SecretRequest(secret)
            if secret.run_id.as_ref() == Some(&source.id)
                && (secret.secret_status == SecretStatus::Pending
                    || (secret.secret_status == SecretStatus::Cancelled
                        && secret.completed_at.is_some()
                        && secret.completed_at == source.completed_at)))
    });
    asks_the_user || asks_for_secret
}

/// Whether the user, or the parent that delegated the task, pressed Stop and
/// the restart came first (`restartStopRequested`).
pub(crate) async fn stop_requested(
    reads: &dyn Reads,
    thread: &Thread,
    source: &Run,
) -> Result<bool, ReadError> {
    let has_stop = async |thread_id: &ThreadId, run_id: &RunId| {
        let filter = RecordFilter {
            turn_item_run_ids: Some(vec![Some(run_id.clone())]),
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_statuses: Some(vec!["completed"]),
            ..RecordFilter::default()
        };
        let read = reads.thread_records(thread_id, &[RecordField::TurnItems], filter);
        Ok(!read.await?.turn_items.is_empty())
    };
    if has_stop(&thread.id, &source.id).await? {
        return Ok(true);
    }
    let forked_from = match &thread.forked_from {
        Some(ForkedFrom::Node(node)) => Some(&node.node_id),
        _ => None,
    };
    let task_id = source.delegated_task_id.as_ref().and_then(Option::as_ref);
    let (Some(Relationship::Subagent), Some(parent), Some(task_id)) = (
        thread.lineage.relationship_to_parent,
        &thread.lineage.parent_thread_id,
        task_id.or(forked_from),
    ) else {
        return Ok(false);
    };
    let filter = RecordFilter {
        subagent_ids: Some(vec![task_id.clone()]),
        ..RecordFilter::default()
    };
    let read = reads.thread_records(parent, &[RecordField::Subagents], filter);
    let tasks = read.await?.subagents;
    // A settled task no longer owns later work in its thread.
    let task = tasks.iter().find(|task| &task.id == task_id);
    match task.filter(|task| task.result.is_none() && task.status.is_open()) {
        Some(Subagent {
            run_id: Some(run_id),
            ..
        }) => has_stop(parent, run_id).await,
        _ => Ok(false),
    }
}

/// Work whose end the agent would have been woken for (`hasOpenAwaitedWork`).
fn has_open_awaited_work(records: &ThreadRecords, provider_thread: &ProviderThread) -> bool {
    let item = records.turn_items.iter().any(|item| {
        head(item).status.is_open()
            && !is_delegation_item(item)
            && cancelled_item_work(item, None).is_some_and(|work| is_awaited(&work))
            && awaiting_provider_thread(item, &records.runs) == Some(&provider_thread.id)
    });
    item || (provider_thread.owner_node_id.is_none()
        && provider_thread
            .pending_background_tasks
            .iter()
            .filter_map(|task| cancelled_roster_work(&roster_task(task)))
            .any(|work| is_awaited(&work)))
}

/// `restartContinuationRun`. `sessions` are those of the thread as they were
/// before recovery stopped any. Ended runs count only with a live session, so
/// records of an old crash wake nothing.
pub(crate) fn run_to_continue<'a>(
    records: &'a ThreadRecords,
    sessions: &[ProviderSession],
    now: Timestamp,
) -> Option<&'a Run> {
    let mut latest: Option<&Run> = None;
    for run in &records.runs {
        if run.status != RunStatus::Queued
            && !never_started(run)
            && latest.is_none_or(|latest| run_ran_after(run, latest))
        {
            latest = Some(run);
        }
    }
    let run = latest?;
    let prepared = run.status == RunStatus::Starting
        && matches!(run.restart_continuation_of_run_id, Some(Some(_)));
    let settled = matches!(run.status, RunStatus::Completed | RunStatus::Waiting);
    if run.status != RunStatus::Running && !prepared && !settled {
        return None;
    }
    if is_blocked(records, run, now, settled)
        || records.thread.provider_instance_id != run.provider_instance_id
    {
        return None;
    }
    let needs_live_turn = !prepared && !settled;
    let provider_thread = records
        .provider_threads
        .iter()
        .find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())?;
    let native = provider_thread.native_thread_ref.as_ref()?;
    if provider_thread.app_thread_id.as_ref() != Some(&records.thread.id)
        || provider_thread.owner_node_id.is_some()
        || provider_thread.provider_instance_id != run.provider_instance_id
        || native.native_id.is_none()
        || native.strength != RefStrength::Strong
        || native.driver != provider_thread.driver
        || (needs_live_turn && provider_thread.status != ProviderThreadStatus::Active)
        || matches!(
            provider_thread.status,
            ProviderThreadStatus::Closed | ProviderThreadStatus::Archived
        )
    {
        return None;
    }
    let session = sessions
        .iter()
        .find(|session| Some(&session.id) == provider_thread.provider_session_id.as_ref())?;
    if session.provider_instance_id != run.provider_instance_id
        || session.driver != provider_thread.driver
        || (!prepared && !is_live(session))
    {
        return None;
    }
    if settled {
        return has_open_awaited_work(records, provider_thread).then_some(run);
    }
    let turn_runs = records.provider_turns.iter().any(|turn| {
        turn.provider_thread_id == provider_thread.id
            && turn.run_attempt_id == run.active_attempt_id
            && turn.status == TurnStatus::Running
    });
    (!needs_live_turn || turn_runs).then_some(run)
}
