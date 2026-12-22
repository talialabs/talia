//! The message that tells a parent's agent of a question its task asked
//! (`DelegatedTaskQuestionReactor.ts`, and `isStaleQuestionWake` in
//! `Orchestrator.ts:2825-2860`).

use talia_contracts::{
    OrchestrationV2Notification as Notification, OrchestrationV2NotificationSource as Source,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as NotificationOutcome,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherKind,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2SubagentStatus as TaskStatus,
};
use talia_model::*;

/// The id of that message; each question is told once.
#[must_use]
pub fn question_wake_id(parent: &ThreadId, request: &RuntimeRequestId) -> String {
    format!("message:delegated-task-question:{parent}:{request}")
}

/// The tasks of a message that says one has a question.
#[must_use]
pub fn question_wake_tasks(notification: Option<&Notification>) -> Option<&[NodeId]> {
    let notification = notification?;
    match &notification.source {
        Source::DelegatedTask(source) if notification.outcome == NotificationOutcome::Updated => {
            Some(&source.task_ids)
        }
        _ => None,
    }
}

#[must_use]
pub fn is_question(request: &RuntimeRequest) -> bool {
    request.kind == RequestKind::Variant1(OtherKind::UserInput)
}

/// An idle task can still go on.
#[must_use]
pub fn is_settled_task(task: &Subagent) -> bool {
    matches!(
        task.status,
        TaskStatus::Completed
            | TaskStatus::Failed
            | TaskStatus::Cancelled
            | TaskStatus::Interrupted
    )
}

/// Whether nobody waits for the answer any more. `asked` are the requests of the
/// task's child, which is not read for a task without one.
#[must_use]
pub fn is_stale_question_wake(
    parent: &ThreadId,
    message: &MessageId,
    task: &Subagent,
    asked: &[RuntimeRequest],
) -> bool {
    if is_settled_task(task) {
        return true;
    }
    if task.child_thread_id.is_none() {
        // Another environment withdraws the message itself.
        return !matches!(task.remote_child, Some(Some(_)));
    }
    !asked.iter().any(|request| {
        is_question(request)
            && request.status == RequestStatus::Pending
            && question_wake_id(parent, &request.id) == message.as_str()
    })
}
