//! The delegated follow-ups that Stop can no longer reach (`cancelIdleOrphans`,
//! `Orchestrator.ts:16794-16886`).
//!
//! A follow-up sent to a task's child thread has no run there until it starts.
//! When the child does nothing any more, no Stop of it would end the task, so
//! Stop of the parent cancels it without guessing which run owned its result.

use std::collections::HashMap;

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin as Origin,
};
use talia_kernel::{Decide, DispatchError, ReadError, RecordFilter};
use talia_model::*;
use talia_rules::{WorkStatus, is_active_run};

use crate::subagent::write_own;
use crate::support::{projection, value};

/// Writes the cancelled tasks after what the command has planned. `subagents` and
/// `turn_items` are the thread's as they were before it.
pub(crate) async fn cancel_idle_orphans(
    cx: &mut Decide<'_>,
    command: &Command,
    subagents: &[Subagent],
    turn_items: &[TurnItem],
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let mut children: HashMap<ThreadId, Option<ThreadRecords>> = HashMap::new();
    let mut idle_children: HashMap<ThreadId, bool> = HashMap::new();
    let mut nodes: Option<Vec<Node>> = None;
    for recorded in subagents {
        let pending = cx.plan.events.iter().rev();
        let task = pending
            .filter_map(|event| match &event.body {
                EventBody::SubagentUpdated(task) if task.id == recorded.id => Some(task.as_ref()),
                _ => None,
            })
            .next()
            .unwrap_or(recorded)
            .clone();
        let Some(child_id) = task.child_thread_id.clone() else {
            continue;
        };
        if task.origin != Origin::AppOwned || !task.status.is_work_active() {
            continue;
        }
        if !children.contains_key(&child_id) {
            let child = read_child(cx, &child_id).await?;
            children.insert(child_id.clone(), child);
        }
        let Some(Some(child)) = children.get(&child_id) else {
            continue;
        };
        let lineage = &child.thread.lineage;
        if lineage.parent_thread_id.as_ref() != Some(&thread_id)
            || lineage.relationship_to_parent != Some(Relationship::Subagent)
            || matches!(&child.thread.forked_from, Some(ForkedFrom::Node(from)) if from.node_id == task.id)
            || (child.runs.iter()).any(|run| value(&run.delegated_task_id) == Some(&task.id))
        {
            continue;
        }
        let idle = match idle_children.get(&child_id) {
            Some(idle) => *idle,
            None => is_idle(cx, child).await?,
        };
        idle_children.insert(child_id, idle);
        if !idle {
            continue;
        }
        let now = cx.now();
        if nodes.is_none() {
            let fields = [RecordField::Nodes];
            let records = cx.records(&thread_id, &fields, RecordFilter::default());
            nodes = Some(records.await?.nodes);
        }
        let task = talia_rules::cancelled_app_owned_task(&task, now);
        let nodes = nodes.as_deref().unwrap_or_default();
        write_own(cx, &thread_id, &task, nodes, turn_items, now);
    }
    Ok(())
}

/// The child's thread, or `None` when there is none any more.
async fn read_child(
    cx: &Decide<'_>,
    child_id: &ThreadId,
) -> Result<Option<ThreadRecords>, DispatchError> {
    let fields = [
        RecordField::Runs,
        RecordField::ProviderThreads,
        RecordField::RuntimeRequests,
        RecordField::TurnItems,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(vec!["command_execution", "dynamic_tool", "subagent"]),
        turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
        ..RecordFilter::default()
    };
    match cx.reads.thread_records(child_id, &fields, filter).await {
        Ok(child) => Ok(Some(child)),
        Err(ReadError::NotFound(_)) => Ok(None),
        Err(error) => Err(projection(child_id, error)),
    }
}

/// Whether nothing runs, waits or is still owed in the child.
async fn is_idle(cx: &Decide<'_>, child: &ThreadRecords) -> Result<bool, DispatchError> {
    let busy = (child.runs.iter()).any(|run| run.status == RunStatus::Queued || is_active_run(run))
        || (child.provider_threads.iter()).any(|thread| {
            thread.status == ProviderThreadStatus::Active
                || !thread.pending_background_tasks.is_empty()
        })
        || (child.runtime_requests.iter()).any(|r| r.status == RequestStatus::Pending)
        || !child.turn_items.is_empty();
    if busy {
        return Ok(false);
    }
    for run in &child.runs {
        let effect = format!("effect:restart-continuation:{}", run.id);
        let continues = cx.reads.effect_is_unsettled(&effect).await;
        if continues.map_err(|error| projection(&child.thread.id, error))? {
            return Ok(false);
        }
    }
    Ok(true)
}
