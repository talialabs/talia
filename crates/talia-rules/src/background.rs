//! Work that outlives a run: background commands, subagents and pull request
//! watches (`shared/orchestrationV2PendingBackgroundWork.ts`).

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2PendingBackgroundTask as PendingTask,
    OrchestrationV2TurnItemStatus as TurnItemStatus,
    OrchestrationV2TurnItemSubagent as SubagentItem,
    OrchestrationV2TurnItemSubagentOrigin as SubagentOrigin, PullRequestState,
    ThreadPullRequestLinkSource as LinkSource,
};
use talia_model::{
    ProviderInstanceId, ProviderThread, ProviderThreadId, PullRequestLink, Run, RunStatus,
    TurnItem, TurnItemId,
};
use talia_prims::js;

use crate::sessions::WorkStatus as _;
use crate::tool_names::is_server_tool;
use crate::turn_items::TurnItemFields as _;

/// What the pending work of a thread is read from.
#[derive(Clone, Copy, Debug, Default)]
pub struct BackgroundWork<'a> {
    pub latest_run: Option<&'a Run>,
    pub provider_threads: &'a [ProviderThread],
    pub turn_items: &'a [TurnItem],
    /// Only this provider thread's tasks count, when there is one.
    pub active_provider_thread_id: Option<&'a ProviderThreadId>,
    pub has_active_run: Option<bool>,
    /// Excludes rolled-back runs; `None` when the caller already filtered them.
    pub runs: Option<&'a [Run]>,
    pub pull_requests: &'a [PullRequestLink],
    /// The provider instance that owns a subagent row, as shell reads join it.
    pub owning_instances: Option<&'a HashMap<TurnItemId, ProviderInstanceId>>,
}

/// Whether an update to this row can have ended background work
/// (`turnItemUpdateCanEndBackgroundWork`).
#[must_use]
pub fn turn_item_update_can_end_background_work(item: &TurnItem) -> bool {
    matches!(
        item,
        TurnItem::CommandExecution(_) | TurnItem::DynamicTool(_) | TurnItem::Subagent(_)
    ) && !item.status().is_work_active()
}

/// The running turn does nothing but wait for another thread
/// (`deriveBlockedOnThreadWait`).
#[must_use]
pub fn blocked_on_thread_wait(active_run: Option<&Run>, turn_items: &[TurnItem]) -> bool {
    let Some(run) = active_run.filter(|run| run.status == RunStatus::Running) else {
        return false;
    };
    let mut has_wait = false;
    for item in turn_items {
        // Plans and text streams can stay open across tool calls without
        // executing work.
        let executes = matches!(
            item,
            TurnItem::CommandExecution(_)
                | TurnItem::DynamicTool(_)
                | TurnItem::Subagent(_)
                | TurnItem::FileChange(_)
                | TurnItem::FileSearch(_)
                | TurnItem::WebSearch(_)
                | TurnItem::Compaction(_)
        );
        // App-owned rows track the child, including the child a blocking
        // delegate is waiting for.
        let tracks_child = matches!(
            item,
            TurnItem::Subagent(item) if item.origin == SubagentOrigin::AppOwned
        );
        if item.run_id() != Some(&run.id)
            || !executes
            || !matches!(
                item.status(),
                TurnItemStatus::Running | TurnItemStatus::Waiting
            )
            || tracks_child
        {
            continue;
        }
        let TurnItem::DynamicTool(tool) = item else {
            return false;
        };
        let name = tool.tool_name.as_ref();
        let waits = name.is_some_and(|name| {
            is_server_tool(name, "t3_thread_wait")
                || (is_server_tool(name, "delegate_task")
                    && tool.input.get("mode").and_then(Value::as_str) == Some("wait"))
        });
        if !waits {
            return false;
        }
        has_wait = true;
    }
    has_wait
}

fn task_json<T: serde::Serialize>(task: &T) -> Option<Map<String, Value>> {
    match talia_contracts::stored::to_value(task) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn text<'a>(task: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    task.get(key).and_then(Value::as_str)
}

/// A provider instance's background subagent outlives its run and still calls
/// tools (`hasPendingBackgroundSubagent`).
#[must_use]
pub fn has_pending_background_subagent(
    tasks: &[PendingTask],
    provider_instance_id: Option<&str>,
) -> bool {
    tasks.iter().any(|task| {
        task_json(task).is_some_and(|task| {
            text(&task, "kind") == Some("subagent")
                && text(&task, "providerInstanceId") == provider_instance_id
        })
    })
}

/// Commands and monitors are as often a dev server or its watchdog as a wait, so
/// they hold only when the agent marks them awaited
/// (`backgroundWorkHoldsCompletion`).
#[must_use]
pub fn background_work_holds_completion(tasks: &[PendingTask]) -> bool {
    tasks.iter().any(|task| {
        matches!(
            task,
            PendingTask::Subagent(_) | PendingTask::BackgroundTask(_)
        ) || task_json(task).is_some_and(|task| task.get("awaited") == Some(&Value::Bool(true)))
    })
}

/// The agent waits on work only a person can finish, such as a sign-in link
/// (`backgroundWorkNeedsUserAction`).
#[must_use]
pub fn background_work_needs_user_action(tasks: &[PendingTask]) -> bool {
    tasks.iter().any(|task| {
        task_json(task).is_some_and(|task| task.get("needsUserAction") == Some(&Value::Bool(true)))
    })
}

const PULL_REQUEST_WATCH_TASK_ID: &str = "pull-request-watch:";

#[must_use]
pub fn is_pull_request_watch_task(task_id: &str) -> bool {
    task_id.starts_with(PULL_REQUEST_WATCH_TASK_ID)
}

/// A monitor wakes the agent once per line, so a progress wake run's completion
/// waits for the monitor to end (`monitorHoldsWakeCompletion`).
#[must_use]
pub fn monitor_holds_wake_completion(
    latest_run_background_wake: bool,
    tasks: &[PendingTask],
) -> bool {
    latest_run_background_wake
        && tasks.iter().any(|task| {
            matches!(task, PendingTask::Monitor(_))
                && task_json(task).is_some_and(|task| {
                    text(&task, "taskId").is_some_and(|id| !is_pull_request_watch_task(id))
                })
        })
}

#[must_use]
pub fn pull_request_watch_task_id(host: &str, repository: &str, number: u64) -> String {
    format!(
        "{PULL_REQUEST_WATCH_TASK_ID}{}/{}#{number}",
        js::to_lower_case(host),
        js::to_lower_case(repository),
    )
}

fn pull_request_watch_tasks(links: &[PullRequestLink]) -> Vec<(String, Map<String, Value>)> {
    links
        .iter()
        .filter(|link| link.source != LinkSource::StackDismissed)
        .filter_map(|link| {
            let watch = link.watch.as_ref()?.as_ref()?;
            let id = pull_request_watch_task_id(&link.host, &link.repository, link.number);
            let mut task = Map::new();
            task.insert("taskId".into(), json!(id));
            task.insert(
                "description".into(),
                json!(format!("Watching pull request #{}", link.number)),
            );
            task.insert("kind".into(), json!("monitor"));
            // Once every check finished, a person moves the pull request next:
            // the watch stays on but holds nothing, unless the agent said it
            // acts on it itself. A merged one holds until its read wakes the
            // agent.
            let idle = watch.checks_pending == Some(Some(false))
                && !matches!(watch.until, Some(Some(_)))
                && link.snapshot.as_ref().map(|snapshot| snapshot.state)
                    != Some(PullRequestState::Merged);
            if !idle {
                task.insert("awaited".into(), json!(true));
            }
            Some((id, task))
        })
        .collect()
}

fn background_items<'a>(
    turn_items: impl IntoIterator<Item = &'a TurnItem>,
    runs: Option<&[Run]>,
) -> impl Iterator<Item = &'a TurnItem> {
    let rolled_back: HashSet<String> = runs
        .unwrap_or_default()
        .iter()
        .filter(|run| run.status == RunStatus::RolledBack)
        .map(|run| run.id.to_string())
        .collect();
    turn_items.into_iter().filter(move |item| {
        let persistent = match item {
            TurnItem::CommandExecution(_) | TurnItem::Subagent(_) => false,
            TurnItem::DynamicTool(tool) => tool.input.get("persistent") == Some(&Value::Bool(true)),
            _ => return false,
        };
        item.status().is_work_active()
            && !persistent
            && item
                .run_id()
                .is_none_or(|run| !rolled_back.contains(run.as_str()))
    })
}

/// The rows Stop ends, without the pending list's settled-run gate
/// (`pendingBackgroundTurnItems`).
#[must_use]
pub fn pending_background_turn_items<'a>(
    turn_items: &'a [TurnItem],
    runs: Option<&[Run]>,
) -> Vec<&'a TurnItem> {
    background_items(turn_items, runs).collect()
}

/// Follow-ups sent to one child thread, here or on a linked environment, are one
/// agent.
fn subagent_child_key(item: &SubagentItem) -> Option<String> {
    if let Some(thread) = &item.child_thread_id {
        return Some(thread.to_string());
    }
    let remote = item.remote_child.as_ref()?.as_ref()?;
    Some(format!(
        "{}:{}",
        remote.environment_id.as_str(),
        remote.thread_id.as_str()
    ))
}

fn native_id(item: &TurnItem) -> Option<&str> {
    let native = match item {
        TurnItem::CommandExecution(item) => item.native_item_ref.as_ref(),
        TurnItem::DynamicTool(item) => item.native_item_ref.as_ref(),
        TurnItem::Subagent(item) => item.native_item_ref.as_ref(),
        _ => None,
    };
    native?
        .native_id
        .as_ref()
        .map(|id| id.as_str())
        .filter(|id| !id.is_empty())
}

fn native_task_id(item: &TurnItem) -> String {
    // A delegated task is addressed by its task id, the one task_status and
    // task_cancel take.
    if let TurnItem::Subagent(item) = item
        && item.origin == SubagentOrigin::AppOwned
    {
        return item.subagent_id.to_string();
    }
    native_id(item)
        .unwrap_or_else(|| item.id().as_str())
        .to_owned()
}

fn non_blank(text: &str) -> Option<&str> {
    Some(js::trim(text)).filter(|text| !text.is_empty())
}

fn description_of(item: &TurnItem) -> Option<&str> {
    if let Some(title) = item.title().and_then(non_blank) {
        return Some(title);
    }
    match item {
        TurnItem::CommandExecution(item) => non_blank(&item.input),
        TurnItem::DynamicTool(item) => item.tool_name.as_ref().and_then(|name| non_blank(name)),
        TurnItem::Subagent(item) => non_blank(&item.prompt),
        _ => None,
    }
}

fn task_of_item(
    task_id: &str,
    item: &TurnItem,
    owning: Option<&HashMap<TurnItemId, ProviderInstanceId>>,
) -> Map<String, Value> {
    let mut task = Map::new();
    task.insert("taskId".into(), json!(task_id));
    if let Some(run) = item.run_id() {
        task.insert("runId".into(), json!(run));
    }
    if let Some(description) = description_of(item) {
        task.insert("description".into(), json!(description));
    }
    // Clients find the turn item by this key when the task id is not the item's.
    if task_id != native_id(item).unwrap_or_else(|| item.id().as_str()) {
        task.insert("nativeItemId".into(), json!(item.id()));
    }
    let kind = match item {
        TurnItem::Subagent(subagent) => {
            if let Some(instance) = owning.and_then(|owning| owning.get(item.id())) {
                task.insert("providerInstanceId".into(), json!(instance));
            }
            if let Some(child) = &subagent.child_thread_id {
                task.insert("childThreadId".into(), json!(child));
            }
            "subagent"
        }
        TurnItem::CommandExecution(command) if command.monitor == Some(Some(true)) => "monitor",
        TurnItem::CommandExecution(_) => "command",
        _ => "background_task",
    };
    task.insert("kind".into(), json!(kind));
    task
}

fn threads_in_scope<'a>(work: &BackgroundWork<'a>) -> impl Iterator<Item = &'a ProviderThread> {
    let active = work.active_provider_thread_id;
    work.provider_threads
        .iter()
        .filter(move |thread| active.is_none_or(|active| &thread.id == active))
}

fn thread_tasks(thread: &ProviderThread) -> impl Iterator<Item = Map<String, Value>> {
    thread
        .pending_background_tasks
        .iter()
        .filter_map(task_json)
        .filter(|task| text(task, "taskId").is_some_and(|id| !id.is_empty()))
}

/// What is still running for a thread between turns
/// (`derivePendingBackgroundWork`).
#[must_use]
pub fn pending_background_work(work: &BackgroundWork<'_>) -> Vec<PendingTask> {
    pending_work_among(work, work.turn_items.iter())
}

/// [`pending_background_work`] for a caller that has only the status of the
/// thread's latest run; `work.latest_run` is not read.
#[must_use]
pub fn pending_background_work_after(
    latest: Option<RunStatus>,
    work: &BackgroundWork<'_>,
) -> Vec<PendingTask> {
    pending_work_from(latest, work, work.turn_items.iter())
}

/// [`pending_background_work`] over some of the rows, ignoring `work.turn_items`.
pub(crate) fn pending_work_among<'a>(
    work: &BackgroundWork<'_>,
    turn_items: impl IntoIterator<Item = &'a TurnItem>,
) -> Vec<PendingTask> {
    pending_work_from(work.latest_run.map(|run| run.status), work, turn_items)
}

fn pending_work_from<'a>(
    latest: Option<RunStatus>,
    work: &BackgroundWork<'_>,
    turn_items: impl IntoIterator<Item = &'a TurnItem>,
) -> Vec<PendingTask> {
    let has_active_run = work.has_active_run.unwrap_or_else(|| {
        work.runs.unwrap_or_default().iter().any(|run| {
            matches!(
                run.status,
                RunStatus::Preparing | RunStatus::Starting | RunStatus::Running
            )
        })
    });
    if has_active_run {
        return Vec::new();
    }
    let parse = |task: Map<String, Value>| serde_json::from_value(Value::Object(task)).ok();
    // A rewind leaves the thread's pull request watches in place.
    let Some(latest_status) = latest.filter(|status| *status != RunStatus::RolledBack) else {
        return pull_request_watch_tasks(work.pull_requests)
            .into_iter()
            .filter_map(|(_, task)| parse(task))
            .collect();
    };
    // `waiting` is completed work awaiting checkpoints.
    if !matches!(
        latest_status,
        RunStatus::Cancelled
            | RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Interrupted
            | RunStatus::Waiting
    ) {
        return Vec::new();
    }

    let mut by_id: IndexMap<String, Map<String, Value>> = IndexMap::new();
    for thread in threads_in_scope(work) {
        for mut task in thread_tasks(thread) {
            let id = text(&task, "taskId").unwrap_or_default().to_owned();
            let is_subagent = text(&task, "kind") == Some("subagent");
            if let Some(existing) = by_id.get_mut(&id) {
                if is_subagent
                    && text(existing, "kind") == Some("subagent")
                    && !existing.contains_key("childThreadId")
                    && let Some(child) = task.get("childThreadId").filter(|child| !child.is_null())
                {
                    existing.insert("childThreadId".into(), child.clone());
                }
                continue;
            }
            let description = text(&task, "description")
                .and_then(non_blank)
                .map(str::to_owned);
            task.remove("description");
            if is_subagent {
                task.insert(
                    "providerInstanceId".into(),
                    json!(thread.provider_instance_id),
                );
            }
            if let Some(description) = description {
                task.insert("description".into(), json!(description));
            }
            by_id.insert(id, task);
        }
    }

    let mut remote_child_of: HashMap<String, String> = HashMap::new();
    for item in background_items(turn_items, work.runs) {
        let id = native_task_id(item);
        let subagent = match item {
            TurnItem::Subagent(item) => Some(item),
            _ => None,
        };
        if let Some(existing) = by_id.get_mut(&id) {
            if let Some(subagent) = subagent
                && text(existing, "kind") == Some("subagent")
                && !existing.contains_key("childThreadId")
                && !remote_child_of.contains_key(&id)
            {
                if let Some(child) = &subagent.child_thread_id {
                    existing.insert("childThreadId".into(), json!(child));
                } else if let Some(key) = subagent_child_key(subagent) {
                    remote_child_of.insert(id, key);
                }
            }
            continue;
        }
        if let Some(subagent) = subagent
            && subagent.child_thread_id.is_none()
            && let Some(key) = subagent_child_key(subagent)
        {
            remote_child_of.insert(id.clone(), key);
        }
        let task = task_of_item(&id, item, work.owning_instances);
        by_id.insert(id, task);
    }

    by_id.extend(pull_request_watch_tasks(work.pull_requests));

    // Follow-up tasks can share a child thread; the pending list counts agents,
    // not messages.
    let mut children: HashSet<String> = HashSet::new();
    by_id
        .into_iter()
        .filter(|(id, task)| {
            if text(task, "kind") != Some("subagent") {
                return true;
            }
            let child = text(task, "childThreadId")
                .map(str::to_owned)
                .or_else(|| remote_child_of.get(id).cloned());
            child.is_none_or(|child| children.insert(child))
        })
        .filter_map(|(_, task)| parse(task))
        .collect()
}

/// The subagents running on a thread, whether or not the parent run still is
/// (`deriveRunningSubagentCount`).
#[must_use]
pub fn running_subagent_count(work: &BackgroundWork<'_>) -> usize {
    if work
        .latest_run
        .is_some_and(|run| run.status == RunStatus::RolledBack)
    {
        return 0;
    }
    let mut by_id: IndexMap<String, Option<String>> = IndexMap::new();
    for thread in threads_in_scope(work) {
        for task in thread_tasks(thread) {
            if text(&task, "kind") != Some("subagent") {
                continue;
            }
            let id = text(&task, "taskId").unwrap_or_default().to_owned();
            let child = text(&task, "childThreadId").map(str::to_owned);
            let existing = by_id.entry(id).or_insert_with(|| child.clone());
            if existing.is_none() {
                *existing = child;
            }
        }
    }
    for item in background_items(work.turn_items, work.runs) {
        let TurnItem::Subagent(subagent) = item else {
            continue;
        };
        let child = subagent_child_key(subagent);
        let existing = by_id
            .entry(native_task_id(item))
            .or_insert_with(|| child.clone());
        if existing.is_none() {
            *existing = child;
        }
    }
    let mut children: HashSet<String> = HashSet::new();
    by_id
        .into_values()
        .filter(|child| {
            child
                .as_ref()
                .is_none_or(|child| children.insert(child.clone()))
        })
        .count()
}
