//! A run that the stop of a server or of its agent cut off, and the run that goes
//! on with it (`RestartBackgroundNote.ts`, `RestartContinuation.ts`).

use std::collections::HashSet;
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2AppThreadSettledOverride as SettledOverride,
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RestartCancelledBackgroundWork as Work,
    OrchestrationV2RestartCancelledBackgroundWorkKind as WorkKind,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherRequestKind,
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2SecretRequestStatus as SecretStatus,
};
use talia_model::*;

use crate::runs::{cancelled_before_start, run_ran_after};
use crate::sessions::{is_delivered_provider_turn, latest_provider_turn_for_attempt};
use crate::usage::latest_root_provider_failure;

const MAX_NOTE_ENTRIES: usize = 10;
/// How long a continuation waits that did not reach its agent, by the starts that
/// failed in a row.
const START_RETRIES: [Duration; 2] = [Duration::from_mins(1), Duration::from_mins(3)];

fn work_of(run: &Run) -> &[Work] {
    let work = run.restart_cancelled_background_work.as_ref();
    work.and_then(Option::as_deref).unwrap_or_default()
}

/// The run that this one goes on with.
pub fn continued_run(run: &Run) -> Option<&RunId> {
    run.restart_continuation_of_run_id.as_ref()?.as_ref()
}

/// The run that goes on with `run`, after every restart that cut it
/// (`latestRestartContinuation`).
#[must_use]
pub fn latest_restart_continuation<'a>(runs: &'a [Run], run: &'a Run) -> &'a Run {
    let mut current = run;
    for _ in 0..runs.len() {
        let next = runs
            .iter()
            .find(|other| continued_run(other) == Some(&current.id));
        let Some(next) = next else { break };
        current = next;
    }
    current
}

/// Whether the end of the work would have woken the agent (`isAwaitedWork`). Most
/// shells and monitors are dev servers, so those only count when the agent said
/// that it waits.
pub fn is_awaited_work(work: &Work) -> bool {
    matches!(work.awaited, Some(Some(_)))
        || !matches!(work.kind, WorkKind::Shell | WorkKind::Monitor)
}

fn is_cancelled_attempt(run: &Run, turns: &[ProviderTurn]) -> bool {
    turns.iter().any(|turn| {
        turn.run_attempt_id == run.active_attempt_id && turn.status == TurnStatus::Cancelled
    })
}

/// The turn itself was over, but background work of it was lost
/// (`isRestartNoteSource`).
pub fn is_restart_note_source(source: &Run, turns: &[ProviderTurn]) -> bool {
    let over = matches!(
        source.status,
        RunStatus::Completed | RunStatus::Waiting | RunStatus::Cancelled
    );
    over && !work_of(source).is_empty() && !is_cancelled_attempt(source, turns)
}

/// `isRestartContinuationSource`
pub fn is_restart_continuation_source(source: &Run, turns: &[ProviderTurn]) -> bool {
    match is_restart_note_source(source, turns) {
        true => work_of(source).iter().any(is_awaited_work),
        false => source.status == RunStatus::Cancelled,
    }
}

/// The agent never took this continuation's prompt, so starting it again repeats
/// nothing (`continuationFailedBeforePrompt`).
pub fn continuation_failed_before_prompt(run: &Run, turns: &[ProviderTurn]) -> bool {
    run.status == RunStatus::Failed
        && continued_run(run).is_some()
        && !turns.iter().any(|turn| {
            turn.run_attempt_id == run.active_attempt_id && is_delivered_provider_turn(turn)
        })
}

/// When to start a continuation again that did not reach its agent. `None` lets it
/// fail (`continuationStartRetryDelayMs`). Reads `runs`, `provider_turns` and the
/// run's `error` items.
pub fn continuation_start_retry(records: &ThreadRecords, run: &Run) -> Option<Duration> {
    let failed = |run: &Run| continuation_failed_before_prompt(run, &records.provider_turns);
    if !failed(run) {
        return None;
    }
    // These fail the same way however often they start.
    let failure = latest_root_provider_failure(Some(run), &records.turn_items);
    if failure.is_some_and(|failure| {
        matches!(
            failure.class,
            FailureClass::UsageLimit
                | FailureClass::PermissionError
                | FailureClass::ValidationError
        )
    }) {
        return None;
    }
    let mut starts = 0;
    let mut current = Some(run);
    while let Some(run) = current.filter(|run| failed(run)) {
        // More starts than waits end it, also when runs name each other in a ring.
        if starts == START_RETRIES.len() {
            return None;
        }
        starts += 1;
        let source = continued_run(run);
        current = records.runs.iter().find(|run| Some(&run.id) == source);
    }
    START_RETRIES.get(starts - 1).copied()
}

/// What keeps the server from going on with the run by itself: the user put the
/// thread away, or has something to answer first (`restartContinuationBlockReason`).
/// Reads `runtime_requests`, `provider_turns` and the `secret_request` items.
/// `settled` is [`is_restart_note_source`].
pub fn restart_block_reason(
    records: &ThreadRecords,
    source: &Run,
    now: Timestamp,
    settled: bool,
) -> Option<&'static str> {
    let thread = &records.thread;
    if thread.archived_at.is_some() {
        return Some("archived");
    }
    if thread.deleted_at.is_some() {
        return Some("deleted");
    }
    if thread.settled_override == Some(SettledOverride::Settled) {
        return Some("settled");
    }
    if thread.snoozed_until.flatten().is_some_and(|end| end > now) {
        return Some("snoozed");
    }
    let attempt = source.active_attempt_id.as_ref();
    let turn = latest_provider_turn_for_attempt(&records.provider_turns, attempt);
    let turn_ended = turn.is_some_and(|turn| {
        matches!(
            turn.status,
            TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Interrupted
        )
    });
    if !settled && turn_ended {
        return Some("provider-turn-ended");
    }
    let asks_the_user = records.runtime_requests.iter().any(|request| {
        let of_the_agent = matches!(
            request.kind,
            RequestKind::Variant1(
                OtherRequestKind::DynamicToolCall | OtherRequestKind::AuthRefresh
            )
        );
        let closed_by_restart = matches!(
            request.status,
            RequestStatus::Expired | RequestStatus::Cancelled
        ) && matches!(
            request.response_capability,
            ResponseCapability::NotResumable(_)
        ) && turn
            .is_some_and(|turn| request.provider_turn_id.as_ref() == Some(&turn.id));
        !of_the_agent
            && !matches!(request.response_capability, ResponseCapability::Message(_))
            && (request.status == RequestStatus::Pending || closed_by_restart)
    });
    if asks_the_user {
        return Some("runtime-request");
    }
    let asks_for_secret = records.turn_items.iter().any(|item| {
        matches!(item, TurnItem::SecretRequest(secret)
            if secret.run_id.as_ref() == Some(&source.id)
                && (secret.secret_status == SecretStatus::Pending
                    || (secret.secret_status == SecretStatus::Cancelled
                        && secret.completed_at.is_some()
                        && secret.completed_at == source.completed_at)))
    });
    asks_for_secret.then_some("secret-request")
}

/// Why the server does not go on with a run by itself, as upstream names it in its
/// log (`continueRestartedRun`, and again in `dispatchMessage`). Reads what
/// [`restart_block_reason`] does, and `runs`.
pub fn restart_refusal(
    records: &ThreadRecords,
    source: &RunId,
    now: Timestamp,
) -> Option<&'static str> {
    let Some(source) = records.runs.iter().find(|run| run.id == *source) else {
        return Some("source-not-found");
    };
    let turns = &records.provider_turns;
    if !is_restart_continuation_source(source, turns)
        && !continuation_failed_before_prompt(source, turns)
    {
        return Some("source-ineligible");
    }
    let settled = is_restart_note_source(source, turns);
    if let Some(reason) = restart_block_reason(records, source, now, settled) {
        return Some(reason);
    }
    let has_newer = records.runs.iter().any(|run| {
        run.id != source.id
            && run.status != RunStatus::Queued
            && !cancelled_before_start(run)
            && run_ran_after(run, source)
    });
    if has_newer {
        return Some("newer-run");
    }
    (records.thread.provider_instance_id != source.provider_instance_id)
        .then_some("provider-changed")
}

/// What a continuation tells the agent it lost.
#[derive(Clone, Debug, PartialEq)]
pub struct LostWork {
    pub work: Vec<Work>,
    /// The turn itself was over, so there is nothing else to go on with.
    pub settled: bool,
}

/// The work lost with the run and with those it goes on with, as far back as the
/// last turn that completed, which was told (`restartContinuationNote`). Reads
/// `runs`, `provider_turns` and `attempts`.
pub fn restart_lost_work(records: &ThreadRecords, source: &Run) -> LostWork {
    let turns = &records.provider_turns;
    let completed: HashSet<&RunAttemptId> = turns
        .iter()
        .filter(|turn| turn.status == TurnStatus::Completed)
        .filter_map(|turn| turn.run_attempt_id.as_ref())
        .collect();
    let has_completed = |run: &Run| {
        let attempt = run.active_attempt_id.as_ref();
        attempt.is_some_and(|attempt| completed.contains(attempt)) || { records.attempts.iter() }
            .any(|attempt| attempt.run_id == run.id && completed.contains(&attempt.id))
    };
    let mut current = source;
    let mut chain = vec![source];
    while !has_completed(current) {
        let previous = continued_run(current);
        let previous = previous.and_then(|id| records.runs.iter().find(|run| run.id == *id));
        let Some(previous) = previous.filter(|run| chain.iter().all(|seen| seen.id != run.id))
        else {
            break;
        };
        chain.push(previous);
        current = previous;
    }
    LostWork {
        work: merge_restart_cancelled_work(chain.into_iter().rev().flat_map(work_of)),
        settled: is_restart_note_source(current, turns),
    }
}

/// The first entry of each identity (`mergeRestartCancelledBackgroundWork`).
pub fn merge_restart_cancelled_work<'a>(work: impl Iterator<Item = &'a Work>) -> Vec<Work> {
    let mut seen = HashSet::new();
    work.filter(|entry| seen.insert(identity(entry)))
        .cloned()
        .collect()
}

fn identity(work: &Work) -> String {
    let kind = work.kind.as_str();
    match work.id.as_ref().and_then(Option::as_deref) {
        None => format!("label:{kind}:{}", work.label),
        Some(id) if work.kind != WorkKind::Subagent => format!("work:{id}"),
        Some(id) => format!(
            "subagent:{}",
            codex_child(id).unwrap_or_else(|| id.to_owned())
        ),
    }
}

/// Older Codex records stored the turn item of `<call id>:<child thread id>`.
fn codex_child(id: &str) -> Option<String> {
    let rest = id.strip_prefix("turn-item:provider:codex:native-item:")?;
    let (call, child) = rest.rsplit_once("%3A")?;
    let is_word = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-');
    let whole =
        !call.is_empty() && !call.contains(':') && !child.is_empty() && child.chars().all(is_word);
    whole.then(|| format!("resume:codex:{child}"))
}

/// Tells the agent what it lost (`restartCancelledBackgroundWorkNote`). `exited`
/// when its process ended while the server went on.
pub fn restart_cancelled_work_note(work: &[Work], exited: bool) -> String {
    let what = match exited {
        true => "the agent runtime process exited",
        false => "the talia server restarted",
    };
    let mut note = format!(
        "Note: {what}, and this background work was cancelled before it finished. It will not report back on its own, so resume or restart what you still need and wait for its result:"
    );
    for entry in work.iter().take(MAX_NOTE_ENTRIES) {
        note.push_str(&format!("\n- {}: {}", entry.kind.as_str(), entry.label));
    }
    if work.len() > MAX_NOTE_ENTRIES {
        let omitted = work.len() - MAX_NOTE_ENTRIES;
        note.push_str(&format!("\n- and {omitted} more"));
    }
    note
}
