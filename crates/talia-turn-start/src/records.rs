//! Questions about a thread's records that starting a turn asks. All of it is
//! computed; nothing here reads or writes.

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2ContextHandoffDeliveryStatus, OrchestrationV2ProviderTurnStatus,
    OrchestrationV2RunAttemptReason, ProviderOptionSelection,
    ThreadTokenUsageSnapshot as ContextUsage,
};
use talia_model::*;
use talia_provider::SessionRuntime;

/// `isDeliveredProviderTurn`
pub(crate) fn is_delivered(turn: &ProviderTurn) -> bool {
    !matches!(turn.prompt_dropped, Some(Some(_)))
}

/// `latestProviderTurnForAttempt`
pub(crate) fn latest_turn_of_attempt<'a>(
    turns: &'a [ProviderTurn],
    attempt: Option<&RunAttemptId>,
) -> Option<&'a ProviderTurn> {
    let attempt = attempt?;
    let mut latest: Option<&ProviderTurn> = None;
    for turn in turns {
        if turn.run_attempt_id.as_ref() == Some(attempt)
            && latest.is_none_or(|latest| turn.ordinal > latest.ordinal)
        {
            latest = Some(turn);
        }
    }
    latest
}

/// The attempts whose prompt reached the agent.
pub(crate) fn delivered_attempts(turns: &[ProviderTurn]) -> HashSet<&RunAttemptId> {
    turns
        .iter()
        .filter(|turn| is_delivered(turn))
        .filter_map(|turn| turn.run_attempt_id.as_ref())
        .collect()
}

pub(crate) fn native_id(thread: &ProviderThread) -> Option<&str> {
    thread.native_thread_ref.as_ref()?.native_id.as_deref()
}

fn attempt_native_id(attempt: &RunAttempt) -> Option<&str> {
    attempt.native_thread_id.as_ref()?.as_deref()
}

/// Provider turns still stored as running although their run is over: an
/// ignored Stop, or an interrupt that was never confirmed
/// (`abandonedProviderTurns`). Each with the run that left it.
pub(crate) fn abandoned_turns(
    records: &ThreadRecords,
    run: &Run,
    provider_thread: &ProviderThreadId,
) -> Vec<(ProviderTurn, Run)> {
    let mut abandoned: HashMap<&RunAttemptId, &Run> = HashMap::new();
    for previous in &records.runs {
        let over = matches!(
            previous.status,
            RunStatus::Failed
                | RunStatus::Interrupted
                | RunStatus::Cancelled
                | RunStatus::RolledBack
        );
        if previous.ordinal >= run.ordinal
            || previous.provider_thread_id.as_ref() != Some(provider_thread)
            || !over
        {
            continue;
        }
        if let Some(attempt) = &previous.active_attempt_id {
            abandoned.insert(attempt, previous);
        }
        for attempt in &records.attempts {
            if attempt.run_id == previous.id {
                abandoned.insert(&attempt.id, previous);
            }
        }
    }
    let running = records.provider_turns.iter().filter(|turn| {
        turn.provider_thread_id == *provider_thread
            && turn.status == OrchestrationV2ProviderTurnStatus::Running
    });
    running
        .filter_map(|turn| {
            let previous = abandoned.get(turn.run_attempt_id.as_ref()?)?;
            Some((turn.clone(), (*previous).clone()))
        })
        .collect()
}

/// A turn sent before Stop can be stored after a later attempt started, so
/// every started attempt after the newest stored one keeps an ordinal of its
/// own (`nextProviderTurnOrdinal`).
pub(crate) fn next_provider_turn_ordinal(
    records: &ThreadRecords,
    provider_thread: &ProviderThreadId,
    attempt: &RunAttemptId,
) -> u64 {
    let turns = || {
        let turns = records.provider_turns.iter();
        turns.filter(|turn| turn.provider_thread_id == *provider_thread)
    };
    let stored: HashSet<_> = turns()
        .filter_map(|turn| turn.run_attempt_id.as_ref())
        .collect();
    let ordinals = run_ordinals(records);
    let mut started: Vec<&RunAttempt> = records
        .attempts
        .iter()
        .filter(|other| {
            other.provider_thread_id == *provider_thread
                && other.id != *attempt
                && other.started_at.is_some()
        })
        .collect();
    started.sort_by_key(|other| {
        let run = ordinals.get(&other.run_id).copied().unwrap_or(0);
        (run, other.attempt_ordinal)
    });
    let unstored = started
        .iter()
        .rev()
        .take_while(|other| !stored.contains(&other.id))
        .count();
    let last = turns().map(|turn| turn.ordinal).max().unwrap_or(0);
    last + 1 + unstored as u64
}

fn run_ordinals(records: &ThreadRecords) -> HashMap<&RunId, u64> {
    let runs = records.runs.iter();
    runs.map(|run| (&run.id, run.ordinal)).collect()
}

/// Whether the agent's native session lost the conversation kept before `run`.
/// A provider that cannot truncate rolls back into an empty session
/// (`nativeSessionMissesKeptTurns`).
pub(crate) fn native_session_misses_kept_turns(
    records: &ThreadRecords,
    provider_thread: &ProviderThread,
    run: &Run,
) -> bool {
    let Some(reference) = &provider_thread.native_thread_ref else {
        return false;
    };
    let native = reference.native_id.as_deref();
    let delivered = delivered_attempts(&records.provider_turns);
    let runs: HashMap<&RunId, &Run> = records.runs.iter().map(|run| (&run.id, run)).collect();
    let accepted = || {
        let attempts = records.attempts.iter();
        attempts.filter(|attempt| delivered.contains(&attempt.id))
    };
    let newest = accepted()
        .filter(|attempt| attempt.provider_thread_id == provider_thread.id)
        .max_by_key(|attempt| {
            let run = runs.get(&attempt.run_id).map_or(0, |run| run.ordinal);
            (run, attempt.attempt_ordinal)
        });
    let Some(newest) = newest else { return false };
    let forked_from_run = matches!(
        records.thread.forked_from,
        Some(talia_contracts::OrchestrationV2AppThreadForkedFrom::Run(_))
    );
    let keeps_history = forked_from_run
        || accepted().any(|attempt| {
            runs.get(&attempt.run_id).is_some_and(|source| {
                source.ordinal < run.ordinal && source.status != RunStatus::RolledBack
            })
        });
    let rolled_back = runs
        .get(&newest.run_id)
        .is_some_and(|run| run.status == RunStatus::RolledBack);
    let moved = newest.native_thread_id.is_some() && attempt_native_id(newest) != native;
    // A summary that this session took carries what it lacks.
    let summarised = records.context_handoffs.iter().any(|handoff| {
        let delivery = handoff.delivery.as_ref().and_then(Option::as_ref);
        handoff.to_provider_thread_id == provider_thread.id
            && delivery.is_some_and(|delivery| {
                Some(delivery.native_thread_id.as_str()) == native
                    && delivery.status != OrchestrationV2ContextHandoffDeliveryStatus::Pending
            })
    });
    keeps_history && (rolled_back || moved) && !summarised
}

/// Ordinal of the latest fresh-context run that started; the agent never sees
/// what came before it again (`contextBoundaryOrdinal`).
pub(crate) fn context_boundary(runs: &[Run], items: &[TurnItem]) -> u64 {
    let boundary = runs.iter().filter(|run| {
        run.fresh_context.flatten() == Some(true)
            && !matches!(run.status, RunStatus::Queued | RunStatus::RolledBack)
            && !(run.status == RunStatus::Cancelled && never_started(run))
            && !is_scheduled_fresh_run(run, items)
    });
    boundary.map(|run| run.ordinal).max().unwrap_or(0)
}

/// A schedule's fresh session is a side conversation; the thread's own one
/// continues past it (`isScheduledFreshRun`).
pub(crate) fn is_scheduled_fresh_run(run: &Run, items: &[TurnItem]) -> bool {
    use talia_contracts::OrchestrationV2UserMessageInputIntent as Intent;
    if run.fresh_context.flatten() != Some(true) {
        return false;
    }
    let prompts = || {
        items.iter().filter_map(|item| match item {
            TurnItem::UserMessage(item)
                if matches!(item.input_intent, Intent::TurnStart | Intent::QueuedTurn) =>
            {
                Some(item)
            }
            _ => None,
        })
    };
    // A steer can replace the run's message; its first prompt still says who sent it.
    let first = prompts()
        .filter(|item| item.run_id.as_ref() == Some(&run.id))
        .min_by_key(|item| item.ordinal);
    let prompt = first.or_else(|| prompts().find(|item| item.message_id == run.user_message_id));
    prompt.is_some_and(|item| matches!(item.scheduled_task_id, Some(Some(_))))
}

/// `neverStarted`
pub(crate) fn never_started(run: &Run) -> bool {
    run.started_at.is_none()
        && run
            .restart_continuation_of_run_id
            .clone()
            .flatten()
            .is_none()
}

/// Held queues can run out of ordinal order; an unfinished run counts as the
/// latest (`runRanAfter`).
pub(crate) fn ran_after(run: &Run, other: &Run) -> bool {
    let end = |run: &Run| run.completed_at.map_or(i64::MAX, |at| at.epoch_millis());
    if end(run) == end(other) {
        run.ordinal > other.ordinal
    } else {
        end(run) > end(other)
    }
}

/// `latestStartedRun` of `RestartBackgroundNote.ts`
pub(crate) fn latest_started_run<'a>(
    runs: impl Iterator<Item = &'a Run>,
    provider_thread: Option<&ProviderThreadId>,
) -> Option<&'a Run> {
    let started = runs.filter(|run| {
        run.provider_thread_id.as_ref() == provider_thread
            && !matches!(run.status, RunStatus::Queued | RunStatus::RolledBack)
            && !never_started(run)
    });
    started.reduce(|latest, run| if ran_after(run, latest) { run } else { latest })
}

/// A turn that was stopped and reached the agent.
pub(crate) struct StoppedTurn<'a> {
    pub run: &'a Run,
    pub turn: &'a ProviderTurn,
    pub native_turn: &'a str,
}

/// The last turn of this provider thread before `run`, if it was stopped and
/// the loaded native session is the one it ran in
/// (`unsettledStoppedProviderTurn`).
pub(crate) fn unsettled_stopped_turn<'a>(
    records: &'a ThreadRecords,
    run: &Run,
    provider_thread: &ProviderThread,
) -> Option<StoppedTurn<'a>> {
    let mut earlier: Vec<&Run> = records
        .runs
        .iter()
        .filter(|previous| {
            previous.ordinal < run.ordinal
                && previous.provider_thread_id.as_ref() == Some(&provider_thread.id)
                && previous.started_at.is_some()
        })
        .collect();
    earlier.sort_by_key(|previous| std::cmp::Reverse(previous.ordinal));
    for previous in earlier {
        let turn = previous.active_attempt_id.as_ref().and_then(|attempt| {
            records.provider_turns.iter().rfind(|turn| {
                turn.run_attempt_id.as_ref() == Some(attempt)
                    && turn.provider_thread_id == provider_thread.id
            })
        });
        let Some(turn) = turn.filter(|turn| is_delivered(turn)) else {
            continue;
        };
        let stopped = matches!(
            previous.status,
            RunStatus::Cancelled | RunStatus::Interrupted
        ) && matches!(
            turn.status,
            OrchestrationV2ProviderTurnStatus::Cancelled
                | OrchestrationV2ProviderTurnStatus::Interrupted
        );
        let native_turn = turn.native_turn_ref.as_ref()?.native_id.as_deref()?;
        let in_session = turn.native_thread_ref.as_ref().and_then(Option::as_ref);
        let loaded = provider_thread.native_thread_ref.as_ref();
        let elsewhere = in_session
            .is_some_and(|theirs| loaded.is_none_or(|ours| ours.native_id != theirs.native_id));
        return (stopped && !elsewhere).then_some(StoppedTurn {
            run: previous,
            turn,
            native_turn,
        });
    }
    None
}

/// The run whose message a manual continuation still has to send, when the
/// agent never got it (`unsentManualContinuationSource`).
pub(crate) fn unsent_continuation_source<'a>(
    run: &Run,
    records: &'a ThreadRecords,
) -> Option<&'a Run> {
    let mut source_id = run.manual_continuation_of_run_id.clone().flatten()?;
    let delivered = delivered_attempts(&records.provider_turns);
    let latest = |run: &RunId, matches: &dyn Fn(&RunAttempt) -> bool| {
        let attempts = records.attempts.iter();
        attempts
            .filter(|attempt| attempt.run_id == *run && matches(attempt))
            .map(|attempt| attempt.attempt_ordinal)
            .max()
            .unwrap_or(0)
    };
    let mut visited = HashSet::new();
    while visited.insert(source_id.clone()) {
        let source = records.runs.iter().find(|run| run.id == source_id)?;
        let accepted = latest(&source_id, &|attempt| delivered.contains(&attempt.id));
        let restarted = latest(&source_id, &|attempt| {
            attempt.reason == OrchestrationV2RunAttemptReason::SteeringRestart
        });
        if restarted > accepted {
            return Some(source);
        }
        if accepted > 0 {
            return None;
        }
        match source.manual_continuation_of_run_id.clone().flatten() {
            None => return Some(source),
            Some(next) => source_id = next,
        }
    }
    None
}

/// Earlier runs of this provider thread whose message never reached the agent
/// (`missedRuns`).
pub(crate) fn missed_runs<'a>(
    records: &'a ThreadRecords,
    run: &Run,
    provider_thread: &ProviderThreadId,
) -> Vec<&'a Run> {
    let delivered = delivered_attempts(&records.provider_turns);
    let dropped: HashSet<_> = records
        .provider_turns
        .iter()
        .filter(|turn| !is_delivered(turn))
        .filter_map(|turn| turn.run_attempt_id.as_ref())
        .collect();
    let earlier = records.runs.iter().filter(|source| {
        source.ordinal < run.ordinal && source.provider_thread_id.as_ref() == Some(provider_thread)
    });
    earlier
        .filter(|source| {
            let attempt = source.active_attempt_id.as_ref();
            let stopped = match source.status {
                RunStatus::Failed | RunStatus::Interrupted => true,
                RunStatus::Cancelled => attempt.is_some_and(|id| dropped.contains(id)),
                _ => false,
            };
            stopped && !attempt.is_some_and(|id| delivered.contains(id))
        })
        .collect()
}

/// Whether the agent's native session already holds a turn of this thread.
pub(crate) fn native_thread_has_turns(
    records: &ThreadRecords,
    stored: &ProviderThread,
    loaded: &ProviderThread,
) -> bool {
    let delivered = delivered_attempts(&records.provider_turns);
    let accepted = || {
        let attempts = records.attempts.iter();
        attempts.filter(|attempt| {
            attempt.provider_thread_id == stored.id && delivered.contains(&attempt.id)
        })
    };
    let native = native_id(loaded);
    // Older attempts have no native id; then all of them are of the one session.
    accepted().any(|attempt| {
        attempt.native_thread_id.is_some()
            && loaded.native_thread_ref.is_some()
            && attempt_native_id(attempt) == native
    }) || (accepted().next().is_some()
        && native == native_id(stored)
        && loaded.native_thread_ref.is_some() == stored.native_thread_ref.is_some()
        && accepted().all(|attempt| attempt.native_thread_id.is_none()))
}

/// See [`known_usage`].
pub(crate) struct KnownUsage {
    pub usage: Option<ContextUsage>,
    /// The window that was reported for the model.
    pub window: Option<u64>,
    /// The loaded native session is the stored one.
    pub same_native: bool,
}

/// How full the native session is as far as anybody knows, or `None` when that
/// says nothing about the loaded one (`latestNativeContextUsage` and
/// `contextUsageForHandoff`, `handoffBudget.ts:23-92`).
pub(crate) fn known_usage(
    records: &ThreadRecords,
    run: &Run,
    stored: &ProviderThread,
    loaded: &ProviderThread,
    session: Option<&dyn SessionRuntime>,
) -> KnownUsage {
    let measured = measured_usage(records, stored);
    let previous_selection = match &measured {
        Some((_, _, selection)) => Some(*selection),
        None => records
            .runs
            .iter()
            .rfind(|source| {
                source.ordinal < run.ordinal
                    && source.started_at.is_some()
                    && source.provider_thread_id.as_ref() == Some(&stored.id)
            })
            .map(|source| &source.model_selection),
    };
    let same_selection =
        previous_selection.is_none_or(|previous| selections_equal(previous, &run.model_selection));
    // The window holds under the new selection, or the adapter knows the new one.
    let reuses = same_selection
        || previous_selection.is_some_and(|previous| {
            session.is_some_and(|session| {
                session.can_reuse_context_usage(previous, &run.model_selection)
            })
        });
    let model_window =
        session.and_then(|session| session.model_context_window(&run.model_selection));
    let of_thread = |thread: &ProviderThread| (*thread.context_usage).clone();
    let thread_usage = of_thread(loaded).or_else(|| of_thread(stored));
    let previous = match measured {
        None => thread_usage,
        Some((used, max, _)) => {
            let mut usage = thread_usage.unwrap_or_else(|| tokens(used));
            usage.used_tokens = used;
            if max.is_some() {
                usage.max_tokens = Some(max);
            }
            Some(usage)
        }
    };
    let both_native = loaded.native_thread_ref.is_some() == stored.native_thread_ref.is_some();
    let same_native = native_id(loaded) == native_id(stored) && both_native;
    let reported = previous
        .as_ref()
        .and_then(|usage| usage.max_tokens.flatten());
    let usage = previous.filter(|_| same_native).map(|previous| {
        if same_selection {
            return previous;
        }
        // The count carries over; the compaction threshold and the rest belong
        // to the model that ran before.
        let reported = reported.filter(|max| *max > 0);
        let window = match reuses {
            true => reported,
            false => model_window.or(reported),
        };
        let mut usage = tokens(previous.used_tokens);
        usage.max_tokens = window.map(Some);
        usage
    });
    KnownUsage {
        window: model_window.or_else(|| reported.filter(|_| usage.is_some() || reuses)),
        usage,
        same_native,
    }
}

fn tokens(used_tokens: u64) -> ContextUsage {
    ContextUsage {
        used_tokens,
        total_processed_tokens: None,
        max_tokens: None,
        input_tokens: None,
        cached_input_tokens: None,
        output_tokens: None,
        reasoning_output_tokens: None,
        last_used_tokens: None,
        last_input_tokens: None,
        last_cached_input_tokens: None,
        last_output_tokens: None,
        last_reasoning_output_tokens: None,
        tool_uses: None,
        duration_ms: None,
        compacts_automatically: None,
        auto_compact_threshold: None,
        cost: None,
        breakdown: None,
    }
}

/// Only turns of the thread's own runs in this native session count.
fn measured_usage<'a>(
    records: &'a ThreadRecords,
    thread: &ProviderThread,
) -> Option<(u64, Option<u64>, &'a ModelSelection)> {
    let native = native_id(thread)?;
    let mut latest: Option<(&str, u64, Option<u64>, &ModelSelection)> = None;
    for turn in &records.provider_turns {
        let Some(usage) = turn.token_usage.as_ref().and_then(Option::as_ref) else {
            continue;
        };
        let attempt = records.attempts.iter().find(|attempt| {
            Some(&attempt.id) == turn.run_attempt_id.as_ref()
                && attempt_native_id(attempt) == Some(native)
                && attempt.provider_thread_id == thread.id
                && attempt.root_node_id == turn.node_id
        });
        let run = attempt.and_then(|attempt| {
            let mut runs = records.runs.iter();
            runs.find(|run| run.id == attempt.run_id && run.status != RunStatus::RolledBack)
        });
        let Some(run) = run.filter(|_| turn.provider_thread_id == thread.id) else {
            continue;
        };
        if latest.is_none_or(|(at, ..)| at < usage.updated_at.as_str()) {
            let max = usage.max_tokens.flatten().filter(|max| *max > 0);
            latest = Some((
                &usage.updated_at,
                usage.used_tokens,
                max,
                &run.model_selection,
            ));
        }
    }
    latest.map(|(_, used, max, selection)| (used, max, selection))
}

/// `modelSelectionsEqual`: the order of options with different ids is ignored.
fn selections_equal(left: &ModelSelection, right: &ModelSelection) -> bool {
    let options = |selection: &ModelSelection| {
        let options = selection.options.iter().flat_map(|options| options.iter());
        let mut options: Vec<ProviderOptionSelection> = options.cloned().collect();
        options.sort_by(|a, b| a.id.cmp(&b.id));
        options
    };
    left.instance_id == right.instance_id
        && left.model == right.model
        && options(left) == options(right)
}
