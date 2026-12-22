//! A held queue goes on, with its next message or a chosen one
//! (`queue.resume` and `queued-run.start`, `Orchestrator.ts:19078-19211`). This
//! releases it; the engine asks the queue to start once that is stored.

use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use super::{find, is_automatic, message_of};
use crate::Services;
use crate::refuse::failed;

/// `chosen` is the run of `queued-run.start`.
pub(super) async fn run(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    chosen: Option<&RunId>,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id();
    let filter = RecordFilter {
        run_statuses: Some(vec![
            RunStatus::Queued,
            RunStatus::Preparing,
            RunStatus::Starting,
            RunStatus::Running,
            RunStatus::Waiting,
        ]),
        include_latest_executed_run: true,
        ..Default::default()
    };
    let mut records = cx.records(thread_id, &[RecordField::Runs], filter).await?;
    if records.thread.archived_at.is_some() || records.thread.deleted_at.is_some() {
        let why = format!("Thread {thread_id} is not active.");
        return Err(failed(cx, command, why));
    }
    let queued = |records: &ThreadRecords| -> Vec<Run> {
        let runs = records.runs.iter();
        runs.filter(|run| run.status == RunStatus::Queued)
            .cloned()
            .collect()
    };
    let queued = queued(&records);
    let filter = RecordFilter {
        message_ids: Some(
            queued
                .iter()
                .map(|run| run.user_message_id.clone())
                .collect(),
        ),
        message_roles: Some(vec!["user"]),
        ..Default::default()
    };
    let messages = cx
        .records(thread_id, &[RecordField::Messages], filter)
        .await?;
    records.messages = messages.messages;

    let selected = chosen
        .and_then(|id| find(&records, id))
        .filter(|run| run.status == RunStatus::Queued);
    if chosen.is_some() {
        let message = selected.and_then(|run| message_of(&records, run));
        let can_start = message.is_some_and(|message| !is_automatic(message))
            && !records.runs.iter().any(rules::is_active_run);
        if !can_start {
            let why = "A queued user message can only be sent now while the thread is stopped.";
            return Err(failed(cx, command, why));
        }
    }
    let in_order = rules::queued_runs_in_delivery_order(&records);
    let next = selected.or(in_order.first().copied());
    let instance = match next {
        Some(run) => &rules::queued_run_model_selection(&records, run).instance_id,
        None => &records.thread.provider_instance_id,
    };
    if limit_holds(cx, &records, instance).await? {
        let why = "Continue the limited thread before resuming its queue.";
        return Err(failed(cx, command, why));
    }
    let project_id = records.thread.project_id.as_str();
    let disabled = { services.settings.get() }.is_some_and(|settings| {
        let settings = settings.current();
        rules::instance_disabled_for_project(&settings, project_id, instance.as_str())
    });
    if selected.is_some() && disabled {
        let why = format!(
            "Provider instance {instance} is disabled for this project. Choose another provider or enable it before sending this message."
        );
        return Err(failed(cx, command, why));
    }
    // A later run can end while an older worktree setup still blocks the queue.
    if records.thread.worktree_path.is_none() {
        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Failed, RunStatus::Interrupted]),
            ..Default::default()
        };
        let ended = cx.records(thread_id, &[RecordField::Runs], filter).await?;
        if rules::worktree_setup_pending(&ended.thread, &ended.runs) {
            let why = "Retry worktree setup or choose a workspace before resuming the queue.";
            return Err(failed(cx, command, why));
        }
    }

    let now = cx.now();
    // The capture of a turn's end can put the start off; the chosen message
    // stays next in line.
    let order: Vec<&RunId> = selected.map_or_else(Vec::new, |selected| {
        let others = in_order.iter().filter(|run| {
            run.id != selected.id && !rules::is_automatic_completion_run(&records, run)
        });
        let others = others.map(|run| &run.id);
        std::iter::once(&selected.id).chain(others).collect()
    });
    for run in &queued {
        let mut run = run.clone();
        run.queue_held = Some(Some(false));
        if let Some((_, position)) = order.iter().zip(1..).find(|(id, _)| ***id == run.id) {
            run.queue_position = Some(Some(position));
        }
        let (id, instance) = (run.id.clone(), run.provider_instance_id.clone());
        let body = EventBody::RunUpdated(Box::new(run));
        let event = EventDraft::new(thread_id.clone(), now, body);
        cx.emit(event.run(id).instance(instance));
    }
    if queued.is_empty() {
        let body = EventBody::ThreadMetadataUpdated(Box::new(records.thread));
        cx.emit(EventDraft::new(thread_id.clone(), now, body));
    }
    Ok(())
}

/// The latest run stopped on the usage limit of the provider that would go on.
async fn limit_holds(
    cx: &Decide<'_>,
    records: &ThreadRecords,
    instance: &ProviderInstanceId,
) -> Result<bool, DispatchError> {
    let latest = rules::latest_executed_run(&records.runs)
        .filter(|run| run.status == RunStatus::Failed && run.provider_instance_id == *instance);
    let Some(latest) = latest else {
        return Ok(false);
    };
    let filter = RecordFilter {
        turn_item_types: Some(vec!["error"]),
        turn_item_statuses: Some(vec!["failed"]),
        turn_item_run_id: Some(latest.id.clone()),
        ..Default::default()
    };
    let fields = [RecordField::TurnItems, RecordField::ProviderSessions];
    let mut failure = cx.records(&records.thread.id, &fields, filter).await?;
    failure.runs.clone_from(&records.runs);
    Ok(rules::usage_limit_holds_queue(
        &failure,
        instance.as_str(),
        None,
    ))
}
