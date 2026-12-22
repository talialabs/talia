//! Delegated tasks: what the parent is told, and which of a child's runs a
//! cancel or a report covers (`Orchestrator.ts`).

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as Delivery,
    OrchestrationV2NotificationSource as NotificationSource,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    OrchestrationV2SubagentOrigin as Origin,
};
use talia_model::{Message, NodeId, Run, RunId, RunStatus, Subagent, Thread, Timestamp};
use talia_prims::js;

use crate::runs::run_ran_after;
use crate::sessions::WorkStatus as _;

/// The most of the results a wake carries itself.
const DELEGATED_RESULT_INLINE_BYTES: usize = 16_000;
/// How many of a child's latest runs its controls read.
pub const DELEGATED_CHILD_RUN_WINDOW: usize = 20;

/// Some agents report the model's id with its thinking level appended.
const THINKING_LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// The text, led by a note when the provider ran another model than was asked for
/// (`withExecutedModelNote`).
#[must_use]
pub fn with_model_note(text: String, requested: &str, executed: Option<&str>) -> String {
    let is_requested = |executed: &str| {
        let level = executed.strip_prefix(requested);
        level.is_some_and(|rest| {
            rest.is_empty() || { rest.strip_prefix('-') }
                .is_some_and(|rest| THINKING_LEVELS.contains(&rest))
        })
    };
    match executed {
        Some(executed) if !is_requested(executed) => format!(
            "Requested model {requested}; the provider reported running {executed}.\n\n{text}"
        ),
        _ => text,
    }
}

/// Stop ended this task, so its result is not delivered to the parent agent
/// (`cancelledAppOwnedTask`).
#[must_use]
pub fn cancelled_app_owned_task(task: &Subagent, now: Timestamp) -> Subagent {
    let mut task = task.clone();
    task.status = talia_contracts::OrchestrationV2SubagentStatus::Cancelled;
    task.completed_at = Some(now);
    task.updated_at = now;
    task.completion_delivery = Some(Some(
        talia_contracts::OrchestrationV2DelegatedCompletionTaskDelivery {
            state: talia_contracts::OrchestrationV2DelegatedCompletionTaskDeliveryState::Disposed,
            observed_by_run_id: None,
            shared_remote_result: None,
        },
    ));
    task
}

/// Whether a delegated task's result will still wake the thread
/// (`delegatedTaskWillWake`).
#[must_use]
pub fn delegated_task_will_wake(thread: &Thread, runs: &[Run], subagents: &[Subagent]) -> bool {
    thread.archived_at.is_none()
        && thread.deleted_at.is_none()
        && subagents.iter().any(|task| {
            let run = runs
                .iter()
                .find(|run| Some(&run.id) == task.run_id.as_ref());
            let delivery = task.completion_delivery.as_ref().and_then(Option::as_ref);
            task.origin == Origin::AppOwned
                && task.status.is_work_active()
                && run.is_some_and(|run| {
                    let owed = run.delegated_completion.as_ref().and_then(Option::as_ref);
                    owed.is_none_or(|owed| owed.disposition == Disposition::Open)
                })
                && !matches!(
                    delivery.map(|delivery| delivery.state),
                    Some(Delivery::Acknowledged | Delivery::Delivered | Delivery::Disposed)
                )
        })
}

/// `title.replace(/\s+/g, " ").trim()`.
fn one_line(text: &str) -> String {
    text.split(js::is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the parent agent reads when delegated tasks finished, with their results
/// while they fit (`delegatedCompletionWakeDetail`).
#[must_use]
pub fn delegated_completion_wake_detail(task_ids: &[NodeId], tasks: &[Subagent]) -> String {
    let mut remaining = DELEGATED_RESULT_INLINE_BYTES;
    let mut details = Vec::with_capacity(task_ids.len());
    for task_id in task_ids {
        let task = tasks.iter().find(|candidate| &candidate.id == task_id);
        let label = match task {
            None => format!("Delegated task {task_id} reached a terminal state"),
            Some(task) => {
                // A follow-up gets a fresh task id; the child thread links it
                // to the task `delegate_task` returned.
                let thread = task
                    .child_thread_id
                    .as_ref()
                    .map(|thread| format!(" in child thread {thread}"))
                    .unwrap_or_default();
                let title = task
                    .title
                    .as_deref()
                    .map(one_line)
                    .filter(|title| !title.is_empty())
                    .map(|title| format!("\"{title}\" "))
                    .unwrap_or_default();
                let status = serde_json::to_value(task.status).unwrap_or_default();
                let tail = js::slice(task_id, -4, None);
                format!(
                    "Delegated task {title}[{}]{thread} (…{tail})",
                    status.as_str().unwrap_or_default()
                )
            }
        };
        let inline = task
            .and_then(|task| task.result.as_deref())
            .map(|result| format!("{label}:\n{result}"))
            .filter(|detail| detail.len() <= remaining);
        details.push(if let Some(detail) = inline {
            remaining -= detail.len();
            detail
        } else {
            format!("{label}. Use task_status with taskId {task_id} to read the result.")
        });
    }
    details.join("\n\n")
}

/// Whether a delegated task of this thread is still at work
/// (`hasRunningDelegatedTasks`).
#[must_use]
pub fn has_running_delegated_tasks(subagents: &[Subagent]) -> bool {
    subagents.iter().any(|task| {
        task.origin == Origin::AppOwned
            && task.child_thread_id.is_some()
            && task.status.is_work_active()
    })
}

/// Monitor-update runs that are never a task's work: queued ones, and completed
/// ones, which only acknowledged the update (`monitorUpdateRunIds`).
#[must_use]
pub fn monitor_update_run_ids<'a>(
    messages: &[Message],
    runs: impl IntoIterator<Item = &'a Run>,
) -> HashSet<&'a RunId> {
    let updates: HashSet<&RunId> = messages
        .iter()
        .filter(|message| {
            matches!(
                &message.notification,
                Some(Some(notification))
                    if matches!(notification.source, NotificationSource::Monitor(_))
                        && notification.outcome == Outcome::Updated
            )
        })
        .filter_map(|message| message.run_id.as_ref())
        .collect();
    runs.into_iter()
        .filter(|run| {
            matches!(run.status, RunStatus::Completed | RunStatus::Queued)
                && updates.contains(&run.id)
        })
        .map(|run| &run.id)
        .collect()
}

/// Callers pass the task's latest work run. A cancel also covers it when the run
/// the cancel stopped can never be a result: it ended before starting, or it
/// completed as a monitor acknowledgement (`cancelCoversRun`).
#[must_use]
pub fn cancel_covers_run(
    runs: &[Run],
    messages: &[Message],
    cancelled_run_id: Option<&RunId>,
    run: &Run,
) -> bool {
    if cancelled_run_id == Some(&run.id) {
        return true;
    }
    let Some(cancelled) = runs
        .iter()
        .find(|candidate| Some(&candidate.id) == cancelled_run_id)
        .filter(|cancelled| cancelled.completed_at.is_some())
    else {
        return false;
    };
    let never_result = cancelled.started_at.is_none()
        || (cancelled.status == RunStatus::Completed
            && monitor_update_run_ids(messages, [cancelled]).contains(&cancelled.id));
    never_result && run_ran_after(cancelled, run)
}

/// `ranSince`.
#[must_use]
pub fn ran_since(run: &Run, floor: &Run) -> bool {
    run.id == floor.id || run_ran_after(run, floor)
}

/// Whether the walk back to a report read far enough: it is exact when it stops
/// at a run that ran since the floor (`reportRunsRead`). `floor` is set when
/// `runs` holds only what ran since it, plus older unfinished and task runs.
#[must_use]
pub fn report_runs_read(
    runs: &[Run],
    messages: &[Message],
    floor: Option<&Run>,
    run: &Run,
    report_runs: &[&Run],
) -> bool {
    let Some(floor) = floor.filter(|_| run.status == RunStatus::Completed) else {
        return true;
    };
    let oldest = report_runs.last().copied().unwrap_or(run);
    if !ran_since(oldest, floor) {
        return false;
    }
    let monitor_runs = monitor_update_run_ids(messages, runs);
    runs.iter().any(|candidate| {
        candidate.id != run.id
            && candidate.started_at.is_some()
            && candidate.status != RunStatus::RolledBack
            && !monitor_runs.contains(&candidate.id)
            && run_ran_after(oldest, candidate)
            && ran_since(candidate, floor)
    })
}
