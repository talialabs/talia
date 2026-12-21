//! Usage limits: which run is stopped on one, and when it may resume
//! (`packages/shared/src/orchestrationV2ThreadError.ts`, `usageLimitHoldsQueue`
//! of `Orchestrator.ts:1310-1335`).

use talia_contracts::{
    OrchestrationV2ProviderFailure as ProviderFailure,
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2TurnItemError as ErrorItem,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_model::{ProviderInstanceId, ProviderSession, Run, RunStatus, Timestamp, TurnItem};
use talia_rules::latest_executed_run;

const REFUSED_CONTINUATION_BACKOFF_MINUTES: [i64; 3] = [2, 5, 15];

/// The newest failure of the run's root node.
fn latest_root_failure<'a>(run: &Run, items: &'a [TurnItem]) -> Option<&'a ProviderFailure> {
    if run.status != RunStatus::Failed {
        return None;
    }
    let mut latest: Option<&ErrorItem> = None;
    for item in items {
        let TurnItem::Error(item) = item else {
            continue;
        };
        if item.status != ItemStatus::Failed
            || item.run_id.as_ref() != Some(&run.id)
            || item.node_id != run.root_node_id
        {
            continue;
        }
        let newer = latest.is_none_or(|latest| {
            (item.updated_at, item.ordinal, item.id.as_str())
                > (latest.updated_at, latest.ordinal, latest.id.as_str())
        });
        if newer {
            latest = Some(item);
        }
    }
    latest.map(|item| &item.failure)
}

/// The latest executed run, when a usage limit stopped it.
pub(crate) fn blocked_run<'a>(
    runs: &'a [Run],
    items: &[TurnItem],
    session_error: Option<&str>,
) -> Option<&'a Run> {
    let executed = latest_executed_run(runs)?;
    if executed.status != RunStatus::Failed {
        return None;
    }
    let failure = latest_root_failure(executed, items)?;
    // A later session error replaces the run's failure.
    if session_error.is_some_and(|error| error != failure.message.as_str()) {
        return None;
    }
    (failure.class == FailureClass::UsageLimit).then_some(executed)
}

/// The reset of a limited run's failure when it is after the run ended; the
/// outer `None` when the run was not stopped by a usage limit.
fn later_reset<'a>(run: &Run, items: &'a [TurnItem]) -> Option<Option<&'a str>> {
    let failure = latest_root_failure(run, items)?;
    if failure.class != FailureClass::UsageLimit {
        return None;
    }
    let ended = run.completed_at.unwrap_or(run.requested_at);
    let reset = failure.reset_at.as_ref().and_then(Option::as_deref);
    Some(reset.filter(|reset| crate::helpers::parse_time(reset).is_some_and(|reset| reset > ended)))
}

/// When usage-limit recovery may resume `run`.
pub(crate) fn recovery_reset_at(run: &Run, runs: &[Run], items: &[TurnItem]) -> Option<String> {
    if let Some(reset) = later_reset(run, items)? {
        return Some(reset.to_owned());
    }
    // A continuation refused with no later reset retries after a backoff.
    let mut refusals: usize = 0;
    let mut current = run;
    for _ in 0..=REFUSED_CONTINUATION_BACKOFF_MINUTES.len() {
        let Some(Some(source)) = &current.usage_limit_continuation_of_run_id else {
            break;
        };
        if later_reset(current, items) != Some(None) {
            break;
        }
        refusals += 1;
        match runs.iter().find(|run| run.id == *source) {
            Some(source) => current = source,
            None => break,
        }
    }
    let minutes = *REFUSED_CONTINUATION_BACKOFF_MINUTES.get(refusals.checked_sub(1)?)?;
    let ended = run.completed_at.unwrap_or(run.requested_at);
    let at = Timestamp::from_epoch_millis(ended.epoch_millis() + minutes * 60_000)?;
    talia_prims::DateTimeUtc::from_millis(at.epoch_millis())
        .map(talia_prims::DateTimeUtc::format_iso)
}

fn latest_session_error<'a>(
    sessions: &'a [ProviderSession],
    instance: &ProviderInstanceId,
) -> Option<&'a str> {
    let mut latest: Option<&ProviderSession> = None;
    for session in sessions {
        if session.provider_instance_id == *instance
            && latest.is_none_or(|latest| session.updated_at > latest.updated_at)
        {
            latest = Some(session);
        }
    }
    latest.and_then(|session| session.last_error.as_deref())
}

/// The provider's latest run stopped on its usage limit and nothing ran after
/// it (`usageLimitHoldsQueue` without a time).
pub(crate) fn holds_queue(
    runs: &[Run],
    items: &[TurnItem],
    sessions: &[ProviderSession],
    instance: &ProviderInstanceId,
) -> bool {
    let of_instance: Vec<Run> = runs
        .iter()
        .filter(|run| run.provider_instance_id == *instance)
        .cloned()
        .collect();
    let error = latest_session_error(sessions, instance);
    let Some(limited) = blocked_run(&of_instance, items, error) else {
        return false;
    };
    latest_executed_run(runs).is_some_and(|latest| latest.id == limited.id)
}
