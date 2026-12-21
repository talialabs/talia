//! Provider failures and usage limits
//! (`shared/orchestrationV2ThreadError.ts`).

use talia_contracts::{
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2TurnItemError as ErrorItem,
    OrchestrationV2TurnItemStatus as TurnItemStatus,
};
use talia_model::{
    ProviderFailure, ProviderSession, Run, RunStatus, ThreadRecords, Timestamp, TurnItem,
};
use talia_prims::datetime::date_parse_in;
use talia_prims::{DateTimeUtc, Zone};

use crate::runs::latest_executed_run;

/// The newest failed error item of the run's root node
/// (`latestRootProviderFailureItem`).
#[must_use]
pub fn latest_root_provider_failure_item<'a>(
    run: Option<&Run>,
    turn_items: &'a [TurnItem],
) -> Option<&'a ErrorItem> {
    let run = run.filter(|run| run.status == RunStatus::Failed)?;
    let mut latest: Option<&ErrorItem> = None;
    for item in turn_items {
        let TurnItem::Error(item) = item else {
            continue;
        };
        if item.status != TurnItemStatus::Failed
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
    latest
}

#[must_use]
pub fn latest_root_provider_failure<'a>(
    run: Option<&Run>,
    turn_items: &'a [TurnItem],
) -> Option<&'a ProviderFailure> {
    latest_root_provider_failure_item(run, turn_items).map(|item| &item.failure)
}

/// What a thread row says about its last failure.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadErrorSummary<'a> {
    pub usage_limit_reset_at: Option<&'a str>,
    pub last_error: Option<&'a str>,
    pub last_error_class: Option<FailureClass>,
    pub last_error_code: Option<&'a str>,
}

/// `threadErrorSummary`: a session error other than the run's failure hides
/// that failure's class and code.
#[must_use]
pub fn thread_error_summary<'a>(
    failure: Option<&'a ProviderFailure>,
    session_error: Option<&'a str>,
) -> ThreadErrorSummary<'a> {
    let current = failure
        .filter(|failure| session_error.is_none_or(|error| error == failure.message.as_str()));
    ThreadErrorSummary {
        usage_limit_reset_at: current
            .filter(|failure| failure.class == FailureClass::UsageLimit)
            .and_then(reset_at),
        last_error: session_error.or_else(|| failure.map(|failure| failure.message.as_str())),
        last_error_class: current.map(|failure| failure.class),
        last_error_code: current.and_then(|failure| failure.code.as_deref()),
    }
}

fn reset_at(failure: &ProviderFailure) -> Option<&str> {
    failure.reset_at.as_ref()?.as_deref()
}

/// `Date.parse` of a provider's timestamp, on a server that runs in UTC.
pub(crate) fn date_parse(text: &str) -> Option<i64> {
    date_parse_in(text, &Zone::utc())
}

/// The latest executed run, when a usage limit stopped it
/// (`usageLimitBlockedRun`).
#[must_use]
pub fn usage_limit_blocked_run<'a>(
    runs: &'a [Run],
    turn_items: &[TurnItem],
    session_error: Option<&str>,
) -> Option<&'a Run> {
    let executed = latest_executed_run(runs).filter(|run| run.status == RunStatus::Failed)?;
    let failure = latest_root_provider_failure(Some(executed), turn_items);
    (thread_error_summary(failure, session_error).last_error_class
        == Some(FailureClass::UsageLimit))
    .then_some(executed)
}

/// The provider's latest run stopped on its usage limit and nothing ran after
/// it. With `now` (automatic starts), a run on another provider since does not
/// lift a reported reset still in the future; an unknown reset is lifted, as
/// transient 429s are (`Orchestrator.ts`, `usageLimitHoldsQueue`). Needs
/// `runs`, `turn_items` and `provider_sessions`.
#[must_use]
pub fn usage_limit_holds_queue(
    records: &ThreadRecords,
    provider_instance_id: &str,
    now: Option<Timestamp>,
) -> bool {
    let mut latest_session: Option<&ProviderSession> = None;
    for session in &records.provider_sessions {
        if session.provider_instance_id.as_str() == provider_instance_id
            && latest_session.is_none_or(|latest| session.updated_at > latest.updated_at)
        {
            latest_session = Some(session);
        }
    }
    let of_provider: Vec<Run> = records
        .runs
        .iter()
        .filter(|run| run.provider_instance_id.as_str() == provider_instance_id)
        .cloned()
        .collect();
    let session_error = latest_session.and_then(|session| session.last_error.as_deref());
    let Some(limited) = usage_limit_blocked_run(&of_provider, &records.turn_items, session_error)
    else {
        return false;
    };
    if latest_executed_run(&records.runs).is_some_and(|run| run.id == limited.id) {
        return true;
    }
    let Some(now) = now else {
        return false;
    };
    latest_root_provider_failure(Some(limited), &records.turn_items)
        .and_then(reset_at)
        .and_then(date_parse)
        .is_some_and(|reset| reset > now.epoch_millis())
}

const REFUSED_CONTINUATION_BACKOFF_MINUTES: [i64; 3] = [2, 5, 15];

/// A usage-limit failure's reset when it is after the run ended. The outer
/// `None` means the run was not limited.
fn later_usage_limit_reset<'a>(run: &Run, turn_items: &'a [TurnItem]) -> Option<Option<&'a str>> {
    let failure = latest_root_provider_failure(Some(run), turn_items)
        .filter(|failure| failure.class == FailureClass::UsageLimit)?;
    let ended = run.completed_at.unwrap_or(run.requested_at).epoch_millis();
    Some(reset_at(failure).filter(|text| date_parse(text).is_some_and(|reset| reset > ended)))
}

/// `run` and the runs its continuation chain retries, as far as the backoff can
/// count (`usageLimitContinuationChain`).
#[must_use]
pub fn usage_limit_continuation_chain<'a>(run: &'a Run, runs: &'a [Run]) -> Vec<&'a Run> {
    let mut chain = vec![run];
    let mut current = run;
    while chain.len() <= REFUSED_CONTINUATION_BACKOFF_MINUTES.len() {
        let Some(Some(source)) = &current.usage_limit_continuation_of_run_id else {
            break;
        };
        let Some(found) = runs.iter().find(|candidate| &candidate.id == source) else {
            break;
        };
        current = found;
        chain.push(current);
    }
    chain
}

/// When recovery retries a continuation refused `refusals` times in a row;
/// `None` once it gives up (`refusedContinuationRetryAt`).
#[must_use]
pub fn refused_continuation_retry_at(ended_at: Timestamp, refusals: usize) -> Option<String> {
    let minutes = REFUSED_CONTINUATION_BACKOFF_MINUTES.get(refusals.checked_sub(1)?)?;
    DateTimeUtc::from_millis(ended_at.epoch_millis() + minutes * 60_000)
        .map(DateTimeUtc::format_iso)
}

/// When usage-limit recovery may resume `run`: the provider's reset when it is
/// after the run ended. A continuation refused with no later reset retries
/// after a backoff; any other limited run without a later reset has nothing to
/// wait for (`usageLimitRecoveryResetAt`).
#[must_use]
pub fn usage_limit_recovery_reset_at(
    run: Option<&Run>,
    runs: &[Run],
    turn_items: &[TurnItem],
) -> Option<String> {
    let run = run?;
    if let Some(reset) = later_usage_limit_reset(run, turn_items)? {
        return Some(reset.to_owned());
    }
    let mut refusals = 0;
    for current in usage_limit_continuation_chain(run, runs) {
        if !matches!(current.usage_limit_continuation_of_run_id, Some(Some(_))) {
            break;
        }
        if later_usage_limit_reset(current, turn_items) != Some(None) {
            break;
        }
        refusals += 1;
    }
    refused_continuation_retry_at(run.completed_at.unwrap_or(run.requested_at), refusals)
}

/// Retains a limited run's outcome when higher-ordinal runs never started
/// (`usageLimitRunPresentedAsLatest`).
#[must_use]
pub fn usage_limit_run_presented_as_latest<'a>(
    runs: &'a [Run],
    turn_items: &[TurnItem],
    session_error: Option<&str>,
) -> Option<&'a Run> {
    usage_limit_blocked_run(runs, turn_items, session_error)
        .filter(|blocked| runs.iter().any(|run| run.ordinal > blocked.ordinal))
}

/// The run a thread row presents: the highest ordinal that is not held back and
/// was not cancelled into an earlier run (`latestUnheldRun`).
#[must_use]
pub fn latest_unheld_run(runs: &[Run]) -> Option<&Run> {
    let mut latest: Option<&Run> = None;
    for run in runs {
        if run.status == RunStatus::Queued && run.queue_held == Some(Some(true)) {
            continue;
        }
        // Steering a queued message cancels its run before it starts and hands
        // the message to the earlier run, which outlives the cancellation.
        let outlived = run.status == RunStatus::Cancelled
            && run.started_at.is_none()
            && run.completed_at.is_some_and(|cancelled_at| {
                runs.iter().any(|earlier| {
                    earlier.ordinal < run.ordinal
                        && earlier.status != RunStatus::Queued
                        && earlier.completed_at.is_none_or(|end| end >= cancelled_at)
                })
            });
        if !outlived && latest.is_none_or(|latest| run.ordinal > latest.ordinal) {
            latest = Some(run);
        }
    }
    latest
}
