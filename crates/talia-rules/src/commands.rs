//! What a command leads to before any state is read: the follow-up commands and
//! effects, and the small facts handlers ask about it (`Orchestrator.ts`).

use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2Checkpoint as Checkpoint,
    OrchestrationV2CommandMessageDispatch as MessageDispatch,
    OrchestrationV2CommandThreadCreate as ThreadCreate,
    OrchestrationV2CommandThreadMetadataUpdate as ThreadMetadataUpdate,
    OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2NotificationSource as NotificationSource,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    OrchestrationV2ThreadForkSourcePoint as SourcePoint,
    OrchestrationV2TurnItemCommandExecution as CommandExecution,
};
use talia_kernel::{EffectRequest, PendingEffect, TitleKind};
use talia_model::{CommandId, Run, RunId, Subagent, ThreadId, ThreadRecords, Timestamp};
use talia_prims::Schedule;

use crate::messages::is_compaction_command;
use crate::runs::latest_stable_run;

/// The output of a workspace preparation row while it runs.
pub const WORKSPACE_PREPARATION_INPUT: &str = "Preparing workspace";
/// How long automatic settlement waits for a queued turn to start.
pub const QUEUED_TURN_START_GRACE_MS: i64 = 2 * 60 * 1_000;
/// How long after it was queued a turn can still steer the active one.
pub const QUEUED_TURN_STEER_WINDOW_MS: i64 = 5 * 60 * 1_000;
pub const RUNTIME_REQUEST_DELIVERY_FAILED_MESSAGE: &str = "T3 Code could not confirm that your answer reached the agent. If the run stays stuck, stop it and try again.";
const WORKSPACE_RESUME_TEXT: &str = "Handoff succeeded. You're in the new worktree. If work remains, continue here. Otherwise, confirm the move and stop.";

fn effect(
    command_id: &CommandId,
    thread_id: &ThreadId,
    request: EffectRequest,
    what: &str,
) -> PendingEffect {
    PendingEffect {
        id: format!("effect:{command_id}:{what}"),
        command_id: command_id.clone(),
        thread_id: thread_id.clone(),
        request,
        available_at: None,
    }
}

/// `pendingThreadTitleGenerationEffect`.
#[must_use]
pub fn thread_title_generation_effect(
    command_id: &CommandId,
    thread_id: &ThreadId,
    kind: TitleKind,
) -> PendingEffect {
    effect(
        command_id,
        thread_id,
        EffectRequest::TitleGenerate { kind },
        "thread-title.generate",
    )
}

/// `delegatedTasksStopEffect`.
#[must_use]
pub fn delegated_tasks_stop_effect(
    command_id: &CommandId,
    thread_id: &ThreadId,
    reason: Option<&str>,
) -> PendingEffect {
    effect(
        command_id,
        thread_id,
        EffectRequest::DelegatedTasksStop {
            reason: reason.map(str::to_owned),
        },
        "delegated-tasks.stop",
    )
}

/// A preparation row that runs again loses what the last attempt printed
/// (`withoutPreparationResult`).
#[must_use]
pub fn without_preparation_result(item: &CommandExecution) -> CommandExecution {
    let mut item = item.clone();
    item.output = None;
    item.exit_code = None;
    item.output_indicates_failure = None;
    item
}

/// The values of `answers` as upstream decodes them: a string, a list of
/// strings, or `{answers}` without any other key; `None` when one is neither
/// (`decodeUserInputAnswers`).
#[must_use]
pub fn decode_user_input_answers(answers: &Value) -> Option<Map<String, Value>> {
    let strings = |value: &Value| {
        value
            .as_array()
            .is_some_and(|list| list.iter().all(Value::is_string))
    };
    answers
        .as_object()?
        .iter()
        .map(|(key, value)| {
            let decoded = if value.is_string() || strings(value) {
                value.clone()
            } else {
                let inner = value.get("answers").filter(|inner| strings(inner))?;
                json!({ "answers": inner })
            };
            Some((key.clone(), decoded))
        })
        .collect()
}

/// A workspace change detaches the session, which can settle the calling run at
/// once, so the follow-up is queued by the same command
/// (`metadataUpdateContinuation`).
///
/// # Errors
/// When the message cannot be built from the command's values.
pub fn metadata_update_continuation(
    command: &ThreadMetadataUpdate,
) -> Result<Option<MessageDispatch>, serde_json::Error> {
    let Some(Some(continuation)) = &command.continuation else {
        return Ok(None);
    };
    let continuation = talia_contracts::stored::to_value(continuation)?;
    let mut message = json!({
        "type": "message.dispatch",
        "commandId": command.command_id,
        "threadId": command.thread_id,
        "messageId": continuation["messageId"],
        "attachments": [],
        "dispatchMode": { "type": "queue_after_active" },
        "createdBy": "agent",
    });
    let extra = match continuation.get("text") {
        Some(text) => json!({ "text": text, "creationSource": "mcp" }),
        None => json!({
            "text": WORKSPACE_RESUME_TEXT,
            "creationSource": "server",
            "senderThreadId": command.thread_id,
            "notification": {
                "source": { "kind": "system" },
                "outcome": "updated",
                "summary": "Resumed thread",
                "sourceRunId": continuation["resumeRunId"],
            },
        }),
    };
    if let (Value::Object(message), Value::Object(extra)) = (&mut message, extra) {
        message.extend(extra);
    }
    serde_json::from_value(message).map(Some)
}

/// The first message of a `thread.create`, dispatched by the same command so
/// that no client sees the thread idle (`threadCreateInitialMessage`).
///
/// # Errors
/// When the message cannot be built from the command's values.
pub fn thread_create_initial_message(
    command: &ThreadCreate,
) -> Result<Option<MessageDispatch>, serde_json::Error> {
    let Some(Some(initial)) = &command.initial_message else {
        return Ok(None);
    };
    let Value::Object(mut message) = talia_contracts::stored::to_value(initial)? else {
        return Ok(None);
    };
    let dispatch_mode = match message.remove("workspaceStrategy") {
        Some(strategy) => json!({ "type": "defer_start", "workspaceStrategy": strategy }),
        None => json!({ "type": "start_immediately" }),
    };
    message.insert("type".into(), json!("message.dispatch"));
    message.insert("commandId".into(), json!(command.command_id));
    message.insert("threadId".into(), json!(command.thread_id));
    message.insert("modelSelection".into(), json!(command.model_selection));
    message.insert("dispatchMode".into(), dispatch_mode);
    message.insert("createdBy".into(), json!(command.created_by));
    message.insert("creationSource".into(), json!(command.creation_source));
    serde_json::from_value(Value::Object(message)).map(Some)
}

/// Whether a message to a delegated task's thread can start work its parent has
/// to hear about (`mayStartSubagentFollowup`).
#[must_use]
pub fn may_start_subagent_followup(command: &MessageDispatch) -> bool {
    if matches!(command.scheduled_task_id, Some(Some(_)))
        || matches!(command.restart_continuation_of_run_id, Some(Some(_)))
        || is_compaction_command(&command.text, &command.attachments)
    {
        return false;
    }
    // Provider wakes can start follow-up work; monitor updates only report
    // progress.
    if let Some(Some(notification)) = &command.notification {
        return !matches!(notification.source, NotificationSource::Monitor(_))
            || notification.outcome != Outcome::Updated;
    }
    command.created_by == Actor::User
        || command.creation_source == CreationSource::Mcp
        || matches!(command.usage_limit_continuation_of_run_id, Some(Some(_)))
}

/// What starts a run, as far as its work-started time depends on it.
#[derive(Clone, Copy, Debug)]
pub struct WakeTrigger<'a> {
    pub created_by: Actor,
    pub creation_source: CreationSource,
    pub sender_thread_id: Option<&'a ThreadId>,
    pub is_notification: bool,
    pub is_delegated_completion: bool,
    pub is_restart_continuation: bool,
}

/// How the trigger reaches the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Immediate,
    AutomaticQueue,
    ExplicitQueue,
}

/// The time to stamp as `workStartedAt` on a run that continues the work before
/// it: wakes, and follow-ups an agent sends without being asked to queue them
/// (`wakeWorkStartedAt`). Needs `runs` and `subagents`.
#[must_use]
pub fn wake_work_started_at(
    records: &ThreadRecords,
    trigger: &WakeTrigger<'_>,
    delivery: Delivery,
) -> Option<Timestamp> {
    let from_agent = trigger.created_by == Actor::Agent
        && trigger.creation_source == CreationSource::Mcp
        && trigger.sender_thread_id.is_some_and(|sender| {
            delivery == Delivery::AutomaticQueue
                || (delivery == Delivery::Immediate
                    && records.subagents.iter().any(|subagent| {
                        is_app_owned(subagent) && subagent.child_thread_id.as_ref() == Some(sender)
                    }))
        });
    if !(trigger.is_notification
        || trigger.is_delegated_completion
        || trigger.is_restart_continuation
        || from_agent)
    {
        return None;
    }
    let mut previous: Option<&Run> = None;
    for run in &records.runs {
        if run.started_at.is_some()
            && previous.is_none_or(|previous| {
                (run.started_at, run.ordinal) > (previous.started_at, previous.ordinal)
            })
        {
            previous = Some(run);
        }
    }
    previous.map(|run| {
        run.work_started_at
            .flatten()
            .or(run.started_at)
            .unwrap_or(run.requested_at)
    })
}

fn is_app_owned(subagent: &Subagent) -> bool {
    subagent.origin == talia_contracts::OrchestrationV2SubagentOrigin::AppOwned
}

/// The run a fork or merge takes its source from (`runForSourcePoint`). Needs
/// `runs`, and the thread's checkpoints.
#[must_use]
pub fn run_for_source_point<'a>(
    runs: &'a [Run],
    checkpoints: &[Checkpoint],
    source_point: &SourcePoint,
) -> Option<&'a Run> {
    let by_id = |id: &RunId| runs.iter().find(|run| &run.id == id);
    match source_point {
        SourcePoint::LatestStable(_) => latest_stable_run(runs),
        SourcePoint::Run(point) => by_id(&point.run_id),
        SourcePoint::Checkpoint(point) => checkpoints
            .iter()
            .find(|checkpoint| checkpoint.id == point.checkpoint_id)
            .and_then(|checkpoint| checkpoint.run_id.as_ref())
            .and_then(by_id),
    }
}

/// How a failed sync of a parent task is retried; startup recovery settles what
/// is still missed after this (`parentTaskSyncRetry`).
#[must_use]
pub fn parent_task_sync_retry() -> Schedule {
    Schedule::exponential(Duration::from_secs(1))
        .at_most(Duration::from_secs(30))
        .within(Duration::from_secs(60 * 60))
}
