//! The continuation the server sends by itself once a usage limit reset
//! (`Orchestrator.ts`, `message.dispatch` with `usageLimitContinuationOfRunId`).

use talia_contracts::{
    OrchestrationV2AppThreadSettledOverride as Settled,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2ProviderFailureClass as FailureClass,
};
use talia_model::{RunId, RuntimeRequest, Thread, ThreadRecords, Timestamp};
use talia_rules as rules;

use crate::refuse::value;

/// What the thread is stored as when the continuation is no longer wanted; the
/// command is then answered and sends nothing. `None` when it is to be sent.
pub(crate) fn refused_continuation(
    records: &ThreadRecords,
    message: &MessageCommand,
    run_id: &RunId,
    now: Timestamp,
) -> Option<Thread> {
    let thread = &records.thread;
    let (runs, items) = (&records.runs, &records.turn_items);
    let run = rules::usage_limit_blocked_run(runs, items, None);
    // `threadShellFromProjection(projection).lastErrorClass`
    let session_error = records
        .provider_sessions
        .iter()
        .filter(|session| session.provider_instance_id == thread.provider_instance_id)
        .rev()
        .max_by_key(|session| session.updated_at)
        .and_then(|session| session.last_error.as_deref());
    let presented = rules::usage_limit_run_presented_as_latest(runs, items, session_error)
        .or_else(|| rules::latest_unheld_run(runs));
    let failure = rules::latest_root_provider_failure(presented, items);
    let limited = rules::thread_error_summary(failure, session_error).last_error_class
        == Some(FailureClass::UsageLimit);

    let recovery = thread.limit_recovery.as_ref().and_then(Option::as_ref);
    let asked = value(&message.usage_limit_recovery_request_id);
    let requested = |recovery: &talia_contracts::OrchestrationV2LimitRecovery| {
        recovery.request_id.as_ref().and_then(Option::as_ref) == asked
    };
    let pending = records
        .runtime_requests
        .iter()
        .any(|request: &RuntimeRequest| {
            request.status == talia_contracts::OrchestrationV2RuntimeRequestStatus::Pending
        });
    let snoozed = thread
        .snoozed_until
        .flatten()
        .is_some_and(|until| until > now);
    let archived = thread.archived_at.is_some();
    let moved = run.map(|run| &run.provider_instance_id) != Some(&thread.provider_instance_id);

    let wanted = run.is_some_and(|run| {
        &run.id == run_id
            && recovery.is_some_and(|recovery| {
                let due = talia_prims::DateTimeUtc::parse(&recovery.reset_at);
                recovery.auto_resume
                    && requested(recovery)
                    && recovery.run_id == run.id
                    && rules::usage_limit_recovery_reset_at(Some(run), runs, items).as_ref()
                        == Some(&recovery.reset_at)
                    && due.is_none_or(|due| due.millis() <= now.epoch_millis())
            })
    }) && limited
        && !archived
        && thread.deleted_at.is_none()
        && thread.settled_override != Some(Settled::Settled)
        && !moved
        && !pending
        && !snoozed;
    if wanted {
        return None;
    }

    let mut stored = thread.clone();
    // Something that can pass is in the way: ask again under a new request id.
    if let Some(recovery) = recovery
        && recovery.auto_resume
        && requested(recovery)
        && recovery.run_id == *run_id
        && (archived || moved || pending || snoozed)
    {
        let mut recovery = recovery.clone();
        recovery.request_id = Some(Some(message.command_id.clone()));
        stored.limit_recovery = Some(Some(recovery));
    }
    Some(stored)
}
