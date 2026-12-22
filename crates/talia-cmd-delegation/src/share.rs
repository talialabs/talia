//! An answer that several tasks of a linked environment share, when the wake
//! that told of it is stopped or deleted: the next of them tells of it
//! (`disposeDelegatedCompletionCohort`, `Orchestrator.ts:4734-4777`).

use talia_contracts::OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState;
use talia_kernel::{Decide, DispatchError, RecordFilter, RemoteResult};
use talia_model::*;

use crate::plan::{self, ParentRecords, Planned, delivery_state, in_state};
use crate::support::{Records, Scope, value};

/// `carried` are the tasks of the stopped wake, `tasks` those of the run it
/// told of, and `stopped_run` the run a Stop is aimed at, which takes nothing
/// over. Returns the tasks of `parent_run` that wait for an answer now.
pub(crate) async fn hand_on(
    cx: &mut Decide<'_>,
    parent_run: &RunId,
    tasks: &[Subagent],
    carried: &[NodeId],
    stopped_run: Option<&RunId>,
) -> Result<Vec<NodeId>, DispatchError> {
    let now = cx.now();
    let mut waiting = Vec::new();
    for task in tasks {
        if !carried.contains(&task.id) || delivery_state(task) != Some(DeliveryState::Claimed) {
            continue;
        }
        let (Some(there), Some(answer)) =
            (value(&task.remote_child), value(&task.remote_result_run_id))
        else {
            continue;
        };
        let filter = RecordFilter {
            subagent_remote_result: Some(RemoteResult {
                environment_id: there.environment_id.to_string(),
                thread_id: there.thread_id.clone(),
                run_id: answer.clone(),
                shared: true,
            }),
            ..Default::default()
        };
        let fields = [RecordField::Subagents];
        let sharers = cx.records(&task.thread_id, &fields, filter).await?;
        for next in sharers.subagents {
            let is_stopped = stopped_run.is_some() && next.run_id.as_ref() == stopped_run;
            if carried.contains(&next.id) || is_stopped {
                continue;
            }
            let id = next.id.clone();
            let is_of_run = next.run_id.as_ref() == Some(parent_run);
            let next = Subagent {
                completion_delivery: in_state(DeliveryState::Pending),
                updated_at: now,
                ..next
            };
            if !tell(cx, next, parent_run, now).await? {
                continue;
            }
            if is_of_run {
                waiting.push(id);
            }
            break;
        }
    }
    Ok(waiting)
}

/// `emitRemoteTaskCompletion` with the run whose wake is stopped: the end of
/// that wake offers what waits for that run, a task of another run needs a wake
/// of its own. Whether the task tells of the answer.
async fn tell(
    cx: &mut Decide<'_>,
    task: Subagent,
    stopped_wake_of: &RunId,
    now: Timestamp,
) -> Result<bool, DispatchError> {
    let records = Records {
        env: cx.env,
        reads: cx.reads,
    };
    let (planned, events) = match task.run_id.as_ref() == Some(stopped_wake_of) {
        true => (Planned::unchanged(task), Vec::new()),
        false => {
            // Several answers can move to one run; each extends its plan.
            let parent = ParentRecords::with_pending(cx, &task.thread_id, &task).await?;
            let planned = plan::plan(&records, &parent, &task, task.clone(), now).await?;
            let instance = &parent.wake.thread.provider_instance_id;
            let events = plan::plan_events(&planned, instance, now);
            (planned, events)
        }
    };
    let told = delivery_state(&planned.task) != Some(DeliveryState::Disposed);
    let mut scope = Scope::of_task(&planned.task, now);
    scope.instance = None;
    cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(planned.task))));
    for event in events {
        cx.emit(event);
    }
    Ok(told)
}
