//! When a compaction is prepared beside a working session, what drops it and
//! when a turn takes it (`BackgroundCompaction.ts`).

use std::collections::{BTreeMap, HashMap};

use talia_contracts::{
    OrchestrationV2ProviderSessionStatus as SessionStatus,
    OrchestrationV2ProviderTurnTokenUsage as TokenUsage,
};
use talia_model::*;
use talia_prims::DateTimeUtc;
use talia_provider::{CompactionSource, CompactionStart};

use crate::model_selections_equal;

/// Codex starts its own background compaction at 65% of its compaction point,
/// so the other agents start there too.
const START_RATIO: f64 = 0.65;

/// The session is close enough to the agent's own compaction point to prepare
/// one beside it (`shouldPrepareBackgroundCompaction`). `session_threshold` is
/// the point the session reports when its token usage does not.
#[must_use]
pub fn should_prepare_background_compaction(
    usage: Option<&TokenUsage>,
    session_threshold: Option<u64>,
    retained_tokens: u64,
) -> bool {
    let Some(usage) = usage else {
        return false;
    };
    let reported = usage
        .auto_compact_threshold
        .as_ref()
        .and_then(Option::as_ref);
    let Some(threshold) = reported.copied().or(session_threshold) else {
        return false;
    };
    #[allow(
        clippy::cast_precision_loss,
        reason = "token counts are far below 2^52"
    )]
    let (used, threshold, retained) = (
        usage.used_tokens as f64,
        threshold as f64,
        retained_tokens as f64,
    );
    used - retained >= START_RATIO * (threshold - retained)
}

/// Whether the event shows that the session moved on from what a compaction was
/// made from (`invalidatesBackgroundCompaction`). Without a source the prepare
/// has read nothing yet, and any change of its session counts.
#[must_use]
pub fn invalidates_background_compaction(
    start: &CompactionStart,
    source: Option<&CompactionSource>,
    event: &EventDraft,
) -> bool {
    let of_thread = event.thread_id == start.app_thread_id;
    match &event.body {
        EventBody::ProviderThreadUpdated(thread) => {
            thread.id == start.provider_thread_id
                && source.is_none_or(|source| {
                    let native = thread.native_thread_ref.as_ref();
                    let native = native.and_then(|reference| reference.native_id.as_deref());
                    thread.provider_session_id.as_ref() != Some(&source.provider_session_id)
                        || native != Some(source.source_native_thread_id.as_str())
                        || (source.requires_unpinned_head
                            && thread.native_conversation_head_ref.is_some())
                })
        }
        EventBody::TurnItemUpdated(item) => matches!(
            item.as_ref(),
            TurnItem::Compaction(item)
                if item.provider_thread_id.as_ref() == Some(&start.provider_thread_id)
        ),
        EventBody::RunCreated(run) => {
            of_thread
                && source.is_none_or(|source| {
                    run.provider_thread_id.as_ref() != Some(&source.provider_thread_id)
                        || !model_selections_equal(&run.model_selection, &source.model_selection)
                })
        }
        EventBody::ThreadModelSelectionUpdated(thread) => {
            of_thread
                && source.is_none_or(|source| {
                    !model_selections_equal(&thread.model_selection, &source.model_selection)
                })
        }
        // A prepare runs on its session's process, and a copy applies only
        // through that session.
        EventBody::ProviderSessionDetached(detached) => {
            of_thread
                && source
                    .is_none_or(|source| detached.provider_session_id == source.provider_session_id)
        }
        EventBody::ProviderSessionUpdated(session) => {
            of_thread
                && source.is_none_or(|source| session.id == source.provider_session_id)
                && matches!(
                    session.status,
                    SessionStatus::Stopped | SessionStatus::Error
                )
        }
        // Stop and Force stop interrupt a run (and may keep the session); a
        // rewind discards runs.
        EventBody::RunUpdated(run) => {
            run.provider_thread_id.as_ref() == Some(&start.provider_thread_id)
                && matches!(run.status, RunStatus::Interrupted | RunStatus::RolledBack)
        }
        EventBody::ThreadArchived(_)
        | EventBody::ThreadDeleted(_)
        | EventBody::ThreadProviderSwitched(_) => of_thread,
        _ => false,
    }
}

/// Whether the run about to start may use the compaction: the same native
/// session, head and selection (`backgroundCompactionMatches`).
#[must_use]
pub fn background_compaction_matches(
    source: &CompactionSource,
    provider_thread: &ProviderThread,
    run: &Run,
) -> bool {
    let native = provider_thread.native_thread_ref.as_ref();
    let native = native.and_then(|reference| reference.native_id.as_deref());
    provider_thread.id == source.provider_thread_id
        && provider_thread.provider_session_id.as_ref() == Some(&source.provider_session_id)
        && native == Some(source.source_native_thread_id.as_str())
        && (!source.requires_unpinned_head
            || provider_thread.native_conversation_head_ref.is_none())
        && run.provider_instance_id == source.provider_instance_id
        && model_selections_equal(&run.model_selection, &source.model_selection)
}

/// The last reported usage of each earlier run on the provider thread, oldest
/// run first. Only runs still in the history count, and none from before its
/// latest compaction (`providerThreadUsageByRun`).
#[must_use]
pub fn provider_thread_usage_by_run<'a>(
    runs: &[Run],
    attempts: &[RunAttempt],
    provider_turns: &'a [ProviderTurn],
    turn_items: &[TurnItem],
    provider_thread_id: &ProviderThreadId,
    before_run_ordinal: u64,
) -> Vec<&'a TokenUsage> {
    let ordinal_of: HashMap<&RunId, u64> = runs
        .iter()
        .filter(|run| run.status != RunStatus::RolledBack)
        .map(|run| (&run.id, run.ordinal))
        .collect();
    let compacted_at = turn_items
        .iter()
        .filter_map(|item| {
            let TurnItem::Compaction(item) = item else {
                return None;
            };
            let ordinal = *ordinal_of.get(item.run_id.as_ref()?)?;
            (item.status == talia_contracts::OrchestrationV2TurnItemStatus::Completed
                && item.provider_thread_id.as_ref() == Some(provider_thread_id)
                && ordinal < before_run_ordinal)
                .then_some(ordinal)
        })
        .max()
        .unwrap_or(0);
    let by_attempt: HashMap<&RunAttemptId, u64> = attempts
        .iter()
        .filter_map(|attempt| {
            let ordinal = *ordinal_of.get(&attempt.run_id)?;
            (ordinal < before_run_ordinal && ordinal >= compacted_at)
                .then_some((&attempt.id, ordinal))
        })
        .collect();
    let mut latest: BTreeMap<u64, &TokenUsage> = BTreeMap::new();
    for turn in provider_turns {
        let attempt = turn.run_attempt_id.as_ref();
        let Some(&ordinal) = attempt.and_then(|attempt| by_attempt.get(attempt)) else {
            continue;
        };
        let Some(usage) = turn.token_usage.as_ref().and_then(Option::as_ref) else {
            continue;
        };
        if turn.provider_thread_id != *provider_thread_id {
            continue;
        }
        let at =
            |usage: &TokenUsage| DateTimeUtc::parse(&usage.updated_at).map(DateTimeUtc::millis);
        let newer = latest.get(&ordinal).is_none_or(
            |current| matches!((at(usage), at(current)), (Some(new), Some(old)) if new >= old),
        );
        if newer {
            latest.insert(ordinal, usage);
        }
    }
    latest.into_values().collect()
}

/// The context sizes before and after taking a copy, with the tail the session
/// grew since the cut (`backgroundCompactionTokenCounts`).
#[must_use]
pub fn background_compaction_token_counts(
    after_token_count: Option<u64>,
    tokens_at_cut: Option<u64>,
    used_tokens_at_cut: u64,
    latest: Option<&TokenUsage>,
) -> Option<(u64, u64)> {
    let (after, latest) = (after_token_count?, latest?);
    // Usage when the copy was started can be past a cut placed behind work still
    // in flight.
    let at_cut = tokens_at_cut.unwrap_or(used_tokens_at_cut);
    let tail = latest.used_tokens.saturating_sub(at_cut);
    Some((latest.used_tokens, after.saturating_add(tail)))
}

/// What the message of the starting run is to a prepared compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionMessage {
    /// A bare `/compact`.
    Compaction,
    /// Another command of the agent, such as `/compact <focus>`.
    OtherSlash,
    Normal,
}

/// Why the starting run switches to the copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionApply {
    Command,
    Due,
    /// It never can again.
    DoesNotFit,
}

/// Whether the starting run takes the copy, or `None` for later
/// (`backgroundCompactionApplyReason`). A bare `/compact` takes it, other
/// commands never do, and other runs only when the last run's growth would pass
/// the compaction point. The copy plus the tail must stay below a known point.
#[must_use]
pub fn background_compaction_apply_reason(
    after_token_count: Option<u64>,
    tokens_at_cut: Option<u64>,
    used_tokens_at_cut: u64,
    message: CompactionMessage,
    usage_by_run: &[&TokenUsage],
    session_threshold: Option<u64>,
) -> Option<CompactionApply> {
    if message == CompactionMessage::OtherSlash {
        return None;
    }
    let latest = usage_by_run.last().copied();
    let reported = latest.and_then(|usage| {
        usage
            .auto_compact_threshold
            .as_ref()
            .and_then(Option::as_ref)
    });
    let threshold = reported.copied().or(session_threshold);
    if after_token_count.is_some() {
        let counts = background_compaction_token_counts(
            after_token_count,
            tokens_at_cut,
            used_tokens_at_cut,
            latest,
        );
        let ((_, after), threshold) = (counts?, threshold?);
        if after >= threshold {
            return Some(CompactionApply::DoesNotFit);
        }
    }
    if message == CompactionMessage::Compaction {
        return Some(CompactionApply::Command);
    }
    let previous = usage_by_run.iter().rev().nth(1)?;
    let (latest, threshold) = (latest?, threshold?);
    let growth = latest.used_tokens.saturating_sub(previous.used_tokens);
    (latest.used_tokens.saturating_add(growth) >= threshold).then_some(CompactionApply::Due)
}
