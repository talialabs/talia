//! Which run of a child thread is a task's result, and whether the task still
//! waits for something (`subagentProjection.ts:422-500`,
//! `RestartBackgroundNote.ts:374-493`).

use std::cmp::Ordering;
use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2DelegatedCompletionTaskDeliveryState as Delivery,
    OrchestrationV2PendingBackgroundTask as PendingTask,
    OrchestrationV2RestartCancelledBackgroundWorkKind as WorkKind,
    OrchestrationV2SubagentStatus as TaskStatus,
};
use talia_model::*;
use talia_rules::{
    self as rules, WorkStatus, background_work_holds_completion, monitor_update_run_ids,
};

use crate::support::value;

pub(crate) fn is_held(run: &Run) -> bool {
    run.status == RunStatus::Queued && value(&run.queue_held) == Some(&true)
}

pub(crate) fn is_terminal(run: &Run) -> bool {
    rules::delegated_task_terminal_status(run.status).is_some()
}

/// The order of [`rules::run_ran_after`], the latest first.
fn latest_first(a: &Run, b: &Run) -> Ordering {
    let end = |run: &Run| (run.completed_at.is_none(), run.completed_at, run.ordinal);
    end(b).cmp(&end(a))
}

/// A run that ended while a restart took its awaited background work away did not
/// do what it was asked (`runOutcome`).
pub(crate) fn run_outcome(run: &Run) -> RunStatus {
    let mut lost = { value(&run.restart_cancelled_background_work).into_iter() }.flatten();
    let awaited = lost.any(|work| {
        value(&work.awaited).is_some() || !matches!(work.kind, WorkKind::Shell | WorkKind::Monitor)
    });
    match run.status {
        RunStatus::Completed | RunStatus::Cancelled if awaited => RunStatus::Interrupted,
        status => status,
    }
}

/// The thread that delegated waits for this task (`subagentHoldsCompletion`).
pub(crate) fn task_holds_completion(task: &Subagent) -> bool {
    let owed = value(&task.completion_delivery)
        .is_some_and(|delivery| matches!(delivery.state, Delivery::Pending | Delivery::Claimed));
    // A child's result is written before its parent's wake, so the parent still
    // owes the follow-up between the two.
    task.status.is_work_active() || (task.status != TaskStatus::Idle && owed)
}

pub(crate) fn background_task_run(task: &PendingTask) -> Option<&RunId> {
    value(match task {
        PendingTask::Subagent(task) => &task.run_id,
        PendingTask::Command(task) => &task.run_id,
        PendingTask::Monitor(task) => &task.run_id,
        PendingTask::BackgroundTask(task) => &task.run_id,
    })
}

pub(crate) fn pending_task_id(task: &PendingTask) -> &str {
    match task {
        PendingTask::Subagent(task) => &task.task_id,
        PendingTask::Command(task) => &task.task_id,
        PendingTask::Monitor(task) => &task.task_id,
        PendingTask::BackgroundTask(task) => &task.task_id,
    }
}

pub(crate) fn pending_tasks(thread: &ProviderThread) -> &[PendingTask] {
    &thread.pending_background_tasks
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Working,
    WaitingForChildren,
    ResultAvailable,
}

pub(crate) struct Progress<'a> {
    pub state: State,
    pub result_run: Option<&'a Run>,
    /// Working only because of a held message the user wrote, which a cancel
    /// does not wait for.
    pub only_awaits_user_run: bool,
}

/// How far a child thread is (`delegatedTaskProgress`). `unsettled`: the task has
/// no result and no cancel, so a run that a monitor woke continued its wait and
/// is its work, not an acknowledgement after its report. Needs `runs`,
/// `messages`, `subagents` and `provider_threads`.
pub(crate) fn progress(child: &ThreadRecords, unsettled: bool) -> Progress<'_> {
    let judged = { child.runs.iter() }.filter(|run| !unsettled || run.status == RunStatus::Queued);
    let monitor_runs = monitor_update_run_ids(&child.messages, judged);
    let work: Vec<&Run> = { child.runs.iter() }
        .filter(|run| !monitor_runs.contains(&run.id) && run.status != RunStatus::RolledBack)
        .collect();
    let active = work.iter().any(|run| !is_terminal(run) && !is_held(run));
    // Held wakes wait on nobody, but a held message the user wrote is the
    // child's next work.
    let user_runs: HashSet<&RunId> = { child.messages.iter() }
        .filter(|message| {
            message.created_by == Actor::User && value(&message.notification).is_none()
        })
        .filter_map(|message| message.run_id.as_ref())
        .collect();
    let awaits_user_run = { work.iter() }.any(|run| is_held(run) && user_runs.contains(&run.id));
    let children =
        child.subagents.iter().any(task_holds_completion) || { child.provider_threads.iter() }
            .any(|thread| background_work_holds_completion(pending_tasks(thread)));
    let result_run = { work.iter().copied() }
        .filter(|run| is_terminal(run) && (run.started_at.is_some() || run.ordinal == 1))
        .min_by(|a, b| latest_first(a, b));
    Progress {
        state: if active || awaits_user_run || result_run.is_none() {
            State::Working
        } else if children {
            State::WaitingForChildren
        } else {
            State::ResultAvailable
        },
        result_run,
        only_awaits_user_run: awaits_user_run && !active && result_run.is_some(),
    }
}

/// A follow-up task's runs: those that name it, and the wakes for subagents they
/// started, which name none (`delegatedTaskRuns`).
pub(crate) fn task_runs<'a>(child: &'a ThreadRecords, task: &NodeId) -> Vec<&'a Run> {
    let named = |run: &&Run| value(&run.delegated_task_id) == Some(task);
    let mut owned: HashSet<&RunId> = { child.runs.iter() }
        .filter(named)
        .map(|run| &run.id)
        .collect();
    let unnamed: HashSet<&RunId> = { child.runs.iter() }
        .filter(|run| value(&run.delegated_task_id).is_none())
        .map(|run| &run.id)
        .collect();
    let mut grew = !owned.is_empty();
    while grew {
        grew = false;
        for message in &child.messages {
            let wakes_for = value(&message.delegated_completion);
            if let (Some(run), Some(wake)) = (&message.run_id, wakes_for)
                && unnamed.contains(run)
                && owned.contains(&wake.parent_run_id)
            {
                grew |= owned.insert(run);
            }
        }
    }
    let runs = child.runs.iter();
    runs.filter(|run| owned.contains(&run.id)).collect()
}

/// The runs still wait for a subagent or for background work they started
/// (`delegatedTaskAwaitsWork`).
pub(crate) fn runs_await_work(
    runs: &[&Run],
    subagents: &[Subagent],
    provider_threads: &[ProviderThread],
) -> bool {
    let is_own = |run: Option<&RunId>| run.is_some_and(|id| runs.iter().any(|run| run.id == *id));
    { subagents.iter() }.any(|task| is_own(task.run_id.as_ref()) && task_holds_completion(task))
        || provider_threads.iter().any(|thread| {
            let own: Vec<PendingTask> = { pending_tasks(thread).iter() }
                .filter(|task| is_own(background_task_run(task)))
                .cloned()
                .collect();
            background_work_holds_completion(&own)
        })
}

/// A follow-up task's latest run, past queued work it no longer waits on, as the
/// first task does it (`delegatedTaskResultRun`).
pub(crate) fn task_result_run<'a>(runs: &[&'a Run]) -> Option<&'a Run> {
    let mut runs = runs.to_vec();
    runs.sort_by_key(|run| std::cmp::Reverse(run.ordinal));
    let awaited: Vec<&Run> = { runs.iter().copied() }
        .filter(|run| !rules::cancelled_before_start(run) && !is_held(run))
        .collect();
    // A reordered queue can finish a newer run before an older one.
    let is_executing = |run: &&&Run| !is_terminal(run) && run.status != RunStatus::Queued;
    { awaited.iter().find(is_executing) }
        .or_else(|| awaited.iter().find(|run| run.status == RunStatus::Queued))
        .or(awaited.first())
        .or(runs.first())
        .copied()
}

/// The same task's completed runs before `run`, the latest first: where its
/// report is when `run` completed without saying anything. Ends at another
/// task's run or at any other outcome (`delegatedTaskReportRuns`).
pub(crate) fn report_runs<'a>(child: &'a ThreadRecords, run: &Run) -> Vec<&'a Run> {
    if run.status != RunStatus::Completed {
        return Vec::new();
    }
    let monitor_runs = monitor_update_run_ids(&child.messages, &child.runs);
    let mut earlier: Vec<&Run> = { child.runs.iter() }
        .filter(|candidate| {
            candidate.id != run.id
                && candidate.started_at.is_some()
                && candidate.status != RunStatus::RolledBack
                && !monitor_runs.contains(&candidate.id)
                && rules::run_ran_after(run, candidate)
        })
        .collect();
    earlier.sort_by(|a, b| latest_first(a, b));
    let end = earlier.iter().position(|candidate| {
        candidate.status != RunStatus::Completed
            || value(&candidate.delegated_task_id) != value(&run.delegated_task_id)
    });
    earlier.truncate(end.unwrap_or(earlier.len()));
    earlier
}
