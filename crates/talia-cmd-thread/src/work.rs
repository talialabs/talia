//! Questions about a thread's records that several commands ask.

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherKind,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2TurnItemSubagentOrigin as ItemOrigin,
};
use talia_model::{ProviderThread, Run, RunStatus, RuntimeRequest, Subagent, TurnItem};
use talia_rules::WorkStatus;

pub(crate) fn pending_requests(
    requests: &[RuntimeRequest],
) -> impl Iterator<Item = &RuntimeRequest> {
    requests
        .iter()
        .filter(|request| request.status == RequestStatus::Pending)
}

pub(crate) fn is_user_input(request: &RuntimeRequest) -> bool {
    matches!(request.kind, RequestKind::Variant1(OtherKind::UserInput))
}

/// A delegated task with a thread of its own that has not finished.
pub(crate) fn is_running_delegated_task(subagent: &Subagent) -> bool {
    subagent.origin == Origin::AppOwned
        && subagent.child_thread_id.is_some()
        && subagent.status.is_work_active()
}

/// The stored form of a pending background task: its id, kind and whether the
/// turn waits for it.
fn background_tasks(thread: &ProviderThread) -> Vec<Value> {
    let tasks = thread.pending_background_tasks.as_ref();
    let Some(Some(tasks)) = tasks else {
        return Vec::new();
    };
    tasks
        .iter()
        .filter_map(|task| talia_contracts::stored::to_value(task).ok())
        .filter(|task| task["taskId"].as_str().is_some_and(|id| !id.is_empty()))
        .collect()
}

/// Background agents or commands keep the latest finished run open, so settling
/// would end them.
pub(crate) fn background_work_holds_completion(
    runs: &[Run],
    provider_threads: &[ProviderThread],
    active_provider_thread_id: Option<&talia_model::ProviderThreadId>,
    turn_items: &[TurnItem],
) -> bool {
    let Some(latest) = runs
        .iter()
        .rev()
        .find(|run| run.status != RunStatus::Queued)
    else {
        return false;
    };
    if !matches!(
        latest.status,
        RunStatus::Cancelled
            | RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Interrupted
            | RunStatus::Waiting
    ) {
        return false;
    }
    let tasks: Vec<Value> = provider_threads
        .iter()
        .filter(|thread| active_provider_thread_id.is_none_or(|id| thread.id == *id))
        .flat_map(background_tasks)
        .collect();
    let held = tasks.iter().any(|task| {
        task["awaited"] == Value::Bool(true)
            || matches!(task["kind"].as_str(), Some("subagent" | "background_task"))
    });
    if held {
        return true;
    }
    let rolled_back = |run_id: Option<&talia_model::RunId>| {
        runs.iter()
            .any(|run| Some(&run.id) == run_id && run.status == RunStatus::RolledBack)
    };
    let known = |task_id: &str| {
        tasks
            .iter()
            .any(|task| task["taskId"].as_str() == Some(task_id))
    };
    turn_items.iter().any(|item| match item {
        TurnItem::DynamicTool(item) => {
            item.status.is_work_active()
                && item.input.get("persistent") != Some(&Value::Bool(true))
                && !rolled_back(item.run_id.as_ref())
                && !known(task_id(item.native_item_ref.as_ref(), item.id.as_str()))
        }
        TurnItem::Subagent(item) => {
            item.origin != ItemOrigin::AppOwned
                && item.status.is_work_active()
                && !rolled_back(item.run_id.as_ref())
                && !known(task_id(item.native_item_ref.as_ref(), item.id.as_str()))
        }
        _ => false,
    })
}

fn task_id<'a>(
    native: Option<&'a talia_contracts::OrchestrationV2ProviderRef>,
    item_id: &'a str,
) -> &'a str {
    native
        .and_then(|native| native.native_id.as_ref())
        .map_or(item_id, |id| id.as_ref())
}
