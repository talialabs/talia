//! What both of upstream's folds do to a record before storing it.

use talia_contracts::OrchestrationV2PendingBackgroundTask as Task;
use talia_model::{Event, ProviderThread, ProviderTurn, RunId, Thread, ThreadVisit};

macro_rules! each_task {
    ($task:expr, $inner:ident => $body:expr) => {
        match $task {
            Task::Subagent($inner) => $body,
            Task::Command($inner) => $body,
            Task::Monitor($inner) => $body,
            Task::BackgroundTask($inner) => $body,
        }
    };
}

fn task_id(task: &Task) -> &str {
    each_task!(task, task => task.task_id.as_str())
}

fn run_of(task: &Task) -> Option<&RunId> {
    each_task!(task, task => task.run_id.as_ref().and_then(Option::as_ref))
}

fn needs_user(task: &Task) -> bool {
    each_task!(task, task => matches!(task.needs_user_action, Some(Some(_))))
}

fn marked_at(task: &Task) -> Option<&String> {
    each_task!(task, task => task.needs_user_action_at.as_ref().and_then(Option::as_ref))
}

fn lacks_stamps(task: &Task) -> bool {
    run_of(task).is_none() || (needs_user(task) && marked_at(task).is_none())
}

/// Whether the event moves its thread's activity time. Thread events carry the
/// thread itself, and opening or stopping a provider process is not work on it.
pub(crate) fn moves_thread(event: &Event) -> bool {
    let kind = event.body.kind();
    !event.cleanup && !kind.starts_with("thread.") && !kind.starts_with("provider-session.")
}

/// Whether storing this thread needs the tasks it had before.
pub(crate) fn needs_stamps(thread: &ProviderThread) -> bool {
    thread.pending_background_tasks.iter().any(lacks_stamps)
}

/// Adapters resend whole rosters without runs, so a task keeps the run it
/// first appeared under, and a wait that needs the user the time it was marked
/// (`ProjectionStore.ts`, `attributePendingBackgroundTasks`).
pub(crate) fn attribute_tasks(
    next: &mut ProviderThread,
    previous: Option<&ProviderThread>,
    event: &Event,
) {
    if !needs_stamps(next) {
        return;
    }
    let known = previous.map_or(&[][..], |thread| &thread.pending_background_tasks);
    for task in &mut next.pending_background_tasks {
        // A `Map` keeps the last of two tasks with one id.
        let prior = known
            .iter()
            .rev()
            .find(|prior| task_id(prior) == task_id(task));
        let owner = run_of(task)
            .or_else(|| match prior {
                None => event.run_id.as_ref(),
                Some(prior) => run_of(prior),
            })
            .cloned();
        let marked = needs_user(task).then(|| {
            marked_at(task)
                .or_else(|| prior.filter(|prior| needs_user(prior)).and_then(marked_at))
                .cloned()
                .unwrap_or_else(|| event.occurred_at.to_string())
        });
        each_task!(task, task => {
            if let Some(owner) = owner {
                task.run_id = Some(Some(owner));
            }
            if let Some(marked) = marked {
                task.needs_user_action_at = Some(Some(marked));
            }
        });
    }
}

/// A visit changes read state only (`applyOrchestrationV2ThreadVisit`).
pub(crate) fn visit(thread: &mut Thread, visit: &ThreadVisit) {
    thread.last_visited_at = visit.last_visited_at;
    if visit.opens.is_some() {
        thread.opens.clone_from(&visit.opens);
    }
}

/// A provider thread a queued run made before any session loaded it.
pub(crate) fn is_queued_placeholder(thread: &ProviderThread) -> bool {
    thread.status.as_str() == "not_loaded"
        && thread.first_run_ordinal.is_none()
        && thread.native_thread_ref.is_none()
        && thread.provider_session_id.is_none()
}

/// A turn update without a usage report keeps the last one
/// (`packages/shared/src/orchestrationV2Timeline.ts`,
/// `withPreviousProviderTurnUsage`).
pub(crate) fn keep_usage(next: &mut ProviderTurn, previous: Option<&ProviderTurn>) {
    if matches!(next.token_usage, Some(Some(_))) {
        return;
    }
    // OpenCode's final step report omits the context size if the session
    // compacted after that step.
    let compacted = next
        .native_turn_ref
        .as_ref()
        .is_some_and(|turn| turn.driver.as_str() == "opencode")
        && next.completed_at.is_some()
        && matches!(next.turn_token_usage, Some(Some(_)));
    if compacted {
        return;
    }
    if let Some(Some(usage)) = previous.and_then(|turn| turn.token_usage.as_ref()) {
        next.token_usage = Some(Some(usage.clone()));
    }
}
