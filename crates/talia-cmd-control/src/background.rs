//! Work an agent left running after its run: which work there is
//! (`orchestrationV2PendingBackgroundWork.ts`), and ending what no process runs
//! any more (`settleBackgroundWork`, `Orchestrator.ts:15150-15434`).

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2SubagentStatus as SubagentStatus, OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{Decide, DispatchError, ReadError, RecordFilter};
use talia_model::*;
use talia_rules::{TurnItemFields, WorkStatus};

use crate::Services;
use crate::support::*;

/// The items Stop ends (`pendingBackgroundTurnItems`).
pub(crate) fn pending_items<'a>(
    items: &'a [TurnItem],
    runs: &[Run],
) -> impl Iterator<Item = &'a TurnItem> {
    let rolled_back: Vec<RunId> = (runs.iter())
        .filter(|run| run.status == RunStatus::RolledBack)
        .map(|run| run.id.clone())
        .collect();
    items.iter().filter(move |item| {
        let persistent = match item {
            TurnItem::CommandExecution(_) | TurnItem::Subagent(_) => false,
            TurnItem::DynamicTool(tool) => tool.input.get("persistent") == Some(&Value::Bool(true)),
            _ => return false,
        };
        !persistent
            && item.status().is_work_active()
            && item.run_id().is_none_or(|run| !rolled_back.contains(run))
    })
}

/// Whether `derivePendingBackgroundWork` lists anything after `latest`.
pub(crate) fn has_pending_work(latest: &Run, records: &ThreadRecords) -> bool {
    let live = records.runs.iter().any(talia_rules::is_live_run);
    let settled = matches!(
        latest.status,
        RunStatus::Cancelled
            | RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Interrupted
            | RunStatus::Waiting
    );
    if live || !settled {
        return false;
    }
    let active = records.thread.active_provider_thread_id.as_ref();
    let tasks = (records.provider_threads.iter())
        .filter(|thread| active.is_none_or(|id| thread.id == *id))
        .any(|thread| {
            thread.pending_background_tasks.iter().any(|task| {
                let task = serde_json::to_value(task).unwrap_or_default();
                task["taskId"].as_str().is_some_and(|id| !id.is_empty())
            })
        });
    tasks
        || pending_items(&records.turn_items, &records.runs)
            .next()
            .is_some()
}

/// Ends the background work of `stopped`, and of every provider thread whose
/// process is gone, up to the run at `through`.
pub(crate) async fn settle_background_work(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
    stopped: Option<&ProviderThreadId>,
    through: u64,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let mut live: HashMap<ProviderThreadId, bool> = HashMap::new();
    let mut seen_children = HashSet::new();
    for item in pending_items(&records.turn_items, &records.runs) {
        let run = item
            .run_id()
            .and_then(|id| records.runs.iter().find(|run| run.id == *id));
        if run.is_some_and(|run| run.ordinal > through) {
            continue;
        }
        if let Some(id) = item.provider_thread_id()
            && Some(id) != stopped
            && is_live(services, records, id, &mut live).await
        {
            continue;
        }
        let scope = Scope::new(command.thread_id().clone(), now)
            .run(item.run_id())
            .node(item.node_id())
            .instance(run.map(|run| &run.provider_instance_id));
        scope.item(cx, close(item, ItemStatus::Interrupted, now));
        if let TurnItem::Subagent(subagent) = item {
            // A native subagent died with the process too.
            let dying = Dying::of(subagent);
            end_native_subagent_trees(cx, records, [dying], &mut seen_children, now).await?;
        }
    }
    for thread in &records.provider_threads {
        if thread.pending_background_tasks.is_empty() {
            continue;
        }
        if Some(&thread.id) == stopped {
            // A refused newer start can take ownership and reject the stopped
            // turn's roster clear. Reconcile it without hiding surviving work.
            let session = live_session(services, thread.provider_session_id.as_ref()).await;
            if let Some(session) = session
                && session.has_background_work(Some(thread)).await
            {
                continue;
            }
        } else if is_live(services, records, &thread.id, &mut live).await {
            continue;
        }
        let scope = Scope::new(command.thread_id().clone(), now)
            .driver(Some(&thread.driver))
            .instance(Some(&thread.provider_instance_id));
        let mut settled = thread.clone();
        if thread.status == ProviderThreadStatus::Active
            && thread.last_run_ordinal.is_some_and(|last| last <= through)
        {
            settled.status = ProviderThreadStatus::Idle;
        }
        settled.pending_background_tasks = Vec::new().into();
        settled.updated_at = now;
        scope.emit(cx, EventBody::ProviderThreadUpdated(Box::new(settled)));
    }
    Ok(())
}

async fn is_live(
    services: &Services,
    records: &ThreadRecords,
    id: &ProviderThreadId,
    known: &mut HashMap<ProviderThreadId, bool>,
) -> bool {
    if let Some(live) = known.get(id) {
        return *live;
    }
    let thread = records
        .provider_threads
        .iter()
        .find(|thread| thread.id == *id);
    let session = thread.and_then(|thread| thread.provider_session_id.as_ref());
    let live = live_session(services, session).await.is_some();
    known.insert(id.clone(), live);
    live
}

/// A subagent whose record may have to be ended.
pub(crate) struct Dying {
    id: NodeId,
    child_thread_id: Option<ThreadId>,
    native: bool,
    instance: ProviderInstanceId,
}

impl Dying {
    /// A native worker known by its record.
    pub fn native(task: &Subagent) -> Self {
        Self {
            id: task.id.clone(),
            child_thread_id: task.child_thread_id.clone(),
            native: true,
            instance: task.provider_instance_id.clone(),
        }
    }

    fn of(item: &talia_contracts::OrchestrationV2TurnItemSubagent) -> Self {
        Self {
            id: item.subagent_id.clone(),
            child_thread_id: item.child_thread_id.clone(),
            native: item.origin.as_str() == Origin::ProviderNative.as_str(),
            instance: item.provider_instance_id.clone(),
        }
    }
}

/// Ends each native subagent's record, its own thread's runless root turns, and
/// the subagents it started there (`endNativeSubagentTrees`).
pub(crate) async fn end_native_subagent_trees(
    cx: &mut Decide<'_>,
    records: &ThreadRecords,
    first: impl IntoIterator<Item = Dying>,
    seen_children: &mut HashSet<ThreadId>,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let ending = Ending::interrupted(now);
    // `None` stands for the command's own thread, which `records` describes.
    let mut children: Vec<ThreadRecords> = Vec::new();
    let mut dying: Vec<(Option<usize>, Dying)> =
        first.into_iter().map(|first| (None, first)).collect();
    let mut next = 0;
    while next < dying.len() {
        let (at, subagent) = &dying[next];
        next += 1;
        let owner = at.map_or(records, |at| &children[at]);
        end_orphaned_native_subagent(cx, owner, &subagent.id, &ending, now);
        let Some(child) = subagent.child_thread_id.clone() else {
            continue;
        };
        if !subagent.native || seen_children.contains(&child) {
            continue;
        }
        seen_children.insert(child.clone());
        let instance = subagent.instance.clone();
        let fields = [
            RecordField::Nodes,
            RecordField::ProviderTurns,
            RecordField::Subagents,
            RecordField::TurnItems,
        ];
        // Runless items are the subagent's; any run there is the user's own.
        let filter = RecordFilter {
            turn_item_run_ids: Some(vec![None]),
            turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
            ..RecordFilter::default()
        };
        let found = match cx.reads.thread_records(&child, &fields, filter).await {
            Ok(found) => found,
            Err(ReadError::NotFound(_)) => continue,
            Err(error) => return Err(projection(&child, error)),
        };
        end_runless_root_turns(cx, &child, &instance, &found, &ending, now);
        let at = Some(children.len());
        for item in &found.turn_items {
            if let TurnItem::Subagent(nested) = item {
                dying.push((at, Dying::of(nested)));
            }
        }
        for nested in &found.subagents {
            if nested.origin == Origin::ProviderNative && nested.run_id.is_none() {
                dying.push((at, Dying::native(nested)));
            }
        }
        children.push(found);
    }
    Ok(())
}

/// The payload ids of one event type this plan already writes (`writtenIds`).
fn written(cx: &Decide<'_>, kind: &str) -> HashSet<String> {
    let events = cx.plan.events.iter();
    let events = events.filter(|event| event.body.kind() == kind);
    events
        .filter_map(|event| match &event.body {
            EventBody::SubagentUpdated(row) => Some(row.id.to_string()),
            EventBody::NodeUpdated(row) => Some(row.id.to_string()),
            EventBody::TurnItemUpdated(row) => Some(row.id().to_string()),
            EventBody::ProviderTurnUpdated(row) => Some(row.id.to_string()),
            _ => None,
        })
        .collect()
}

/// How a stopped worker ended.
pub(crate) struct Ending {
    pub status: RemoteOutcome,
    pub completed_at: Timestamp,
    /// Replaces the worker's result when the provider said what it was.
    pub result: Option<Option<String>>,
}

impl Ending {
    pub fn interrupted(now: Timestamp) -> Self {
        Self {
            status: RemoteOutcome::Interrupted,
            completed_at: now,
            result: None,
        }
    }

    fn subagent(&self) -> SubagentStatus {
        match self.status {
            RemoteOutcome::Completed => SubagentStatus::Completed,
            RemoteOutcome::Failed => SubagentStatus::Failed,
            RemoteOutcome::Cancelled => SubagentStatus::Cancelled,
            RemoteOutcome::Interrupted => SubagentStatus::Interrupted,
        }
    }

    fn node(&self) -> NodeStatus {
        match self.status {
            RemoteOutcome::Completed => NodeStatus::Completed,
            RemoteOutcome::Failed => NodeStatus::Failed,
            RemoteOutcome::Cancelled => NodeStatus::Cancelled,
            RemoteOutcome::Interrupted => NodeStatus::Interrupted,
        }
    }

    fn item(&self) -> ItemStatus {
        match self.status {
            RemoteOutcome::Completed => ItemStatus::Completed,
            RemoteOutcome::Failed => ItemStatus::Failed,
            RemoteOutcome::Cancelled => ItemStatus::Cancelled,
            RemoteOutcome::Interrupted => ItemStatus::Interrupted,
        }
    }

    fn turn(&self) -> TurnStatus {
        match self.status {
            RemoteOutcome::Completed => TurnStatus::Completed,
            RemoteOutcome::Failed => TurnStatus::Failed,
            RemoteOutcome::Cancelled => TurnStatus::Cancelled,
            RemoteOutcome::Interrupted => TurnStatus::Interrupted,
        }
    }
}

/// `endOrphanedNativeSubagent` (`subagentProjection.ts`).
pub(crate) fn end_orphaned_native_subagent(
    cx: &mut Decide<'_>,
    records: &ThreadRecords,
    id: &NodeId,
    ending: &Ending,
    now: Timestamp,
) {
    let subagent = records.subagents.iter().find(|task| task.id == *id);
    let Some(task) = subagent.filter(|task| task.origin == Origin::ProviderNative) else {
        return;
    };
    let scope = Scope::new(task.thread_id.clone(), now)
        .run(task.run_id.as_ref())
        .node(Some(id))
        .instance(Some(&task.provider_instance_id));
    let subagents = written(cx, "subagent.updated");
    // An idle worker is already settled. Only the live session could still attest
    // it was waiting.
    if task.parked == Some(Some(Default::default())) && task.status == SubagentStatus::Idle {
        if !subagents.contains(id.as_str()) {
            let mut row = task.clone();
            row.parked = None;
            row.updated_at = now;
            let scope = scope.driver(Some(&task.driver));
            scope.emit(cx, EventBody::SubagentUpdated(Box::new(row)));
        }
        return;
    }
    if task.status.is_work_active() && !subagents.contains(id.as_str()) {
        let mut row = task.clone();
        row.status = ending.subagent();
        row.completed_at = Some(ending.completed_at);
        row.updated_at = now;
        if let Some(result) = &ending.result {
            row.result = result.clone();
        }
        let scope = scope.clone().driver(Some(&task.driver));
        scope.emit(cx, EventBody::SubagentUpdated(Box::new(row)));
    }
    let node = records.nodes.iter().find(|node| node.id == *id);
    if let Some(node) = node
        && node.status.is_work_active()
        && !written(cx, "node.updated").contains(id.as_str())
    {
        let mut row = node.clone();
        row.status = ending.node();
        row.completed_at = Some(ending.completed_at);
        scope.emit(cx, EventBody::NodeUpdated(Box::new(row)));
    }
    let item = records
        .turn_items
        .iter()
        .find(|item| matches!(item, TurnItem::Subagent(found) if found.subagent_id == *id));
    if let Some(item) = item
        && item.status().is_work_active()
        && !written(cx, "turn-item.updated").contains(item.id().as_str())
    {
        let mut row = close_as_of(item, ending.item(), ending.completed_at, now);
        if let TurnItem::Subagent(row) = &mut row
            && let Some(result) = &ending.result
        {
            row.result = result.clone();
        }
        scope.item(cx, row);
    }
}

/// `endRunlessRootTurns` (`subagentProjection.ts`).
pub(crate) fn end_runless_root_turns(
    cx: &mut Decide<'_>,
    thread_id: &ThreadId,
    instance: &ProviderInstanceId,
    records: &ThreadRecords,
    ending: &Ending,
    now: Timestamp,
) {
    let nodes = written(cx, "node.updated");
    let items = written(cx, "turn-item.updated");
    let turns = written(cx, "provider-turn.updated");
    let scope = Scope::new(thread_id.clone(), now).instance(Some(instance));
    for node in &records.nodes {
        if node.kind != NodeKind::RootTurn || node.run_id.is_some() || !node.status.is_work_active()
        {
            continue;
        }
        let scope = scope.clone().node(Some(&node.id));
        if !nodes.contains(node.id.as_str()) {
            let mut row = node.clone();
            row.status = ending.node();
            row.completed_at = Some(ending.completed_at);
            scope.emit(cx, EventBody::NodeUpdated(Box::new(row)));
        }
        for item in &records.turn_items {
            if item.node_id() != Some(&node.id)
                || item.run_id().is_some()
                || !item.status().is_work_active()
                || items.contains(item.id().as_str())
            {
                continue;
            }
            // A command still running when the worker finished did not succeed.
            let tool = matches!(
                item,
                TurnItem::CommandExecution(_) | TurnItem::DynamicTool(_)
            );
            let status = match ending.item() {
                ItemStatus::Completed if tool => ItemStatus::Failed,
                status => status,
            };
            let mut row = close_as_of(item, status, ending.completed_at, now);
            if !matches!(row, TurnItem::ProposedPlan(_)) {
                stop_streaming(&mut row);
            }
            scope.item(cx, row);
        }
        for turn in &records.provider_turns {
            if turn.node_id != node.id
                || turn.run_attempt_id.is_some()
                || !matches!(turn.status, TurnStatus::Pending | TurnStatus::Running)
                || turns.contains(turn.id.as_str())
            {
                continue;
            }
            let mut row = turn.clone();
            row.status = ending.turn();
            row.completed_at = Some(ending.completed_at);
            scope.emit(cx, EventBody::ProviderTurnUpdated(Box::new(row)));
        }
    }
}
