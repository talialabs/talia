//! What the agent is told ahead of the user's words about work that a server
//! restart or a Stop ended (`RestartBackgroundNote.ts`).

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RestartCancelledBackgroundWork as Work, OrchestrationV2SubagentOrigin,
    OrchestrationV2SubagentStatus, PullRequestState, ThreadPullRequestLinkSource,
};
use talia_model::*;
use talia_prims::js;

use crate::records::{latest_started_run, latest_turn_of_attempt, ran_after};

const MAX_LABEL: usize = 160;
const MAX_ENTRIES: usize = 10;

pub(crate) const SERVER_FAILURE_INTERRUPT: &str = "Note: T3 Code stopped your previous turn because of a server error, not because of the user. A tool call reported as rejected or interrupted by the user in that turn was cut short by that error; no person asked you to stop.";

fn list(first: &str, entries: impl ExactSizeIterator<Item = String>) -> String {
    let omitted = entries.len().saturating_sub(MAX_ENTRIES);
    let mut lines = vec![first.to_owned()];
    lines.extend(entries.take(MAX_ENTRIES));
    if omitted > 0 {
        lines.push(format!("- and {omitted} more"));
    }
    lines.join("\n")
}

/// `restartCancelledBackgroundWorkNote`
pub(crate) fn restart_cancelled(work: &[Work]) -> String {
    list(
        "Note: the T3 server restarted, and this background work was cancelled before it finished. It will not report back on its own, so resume or restart what you still need and wait for its result:",
        work.iter()
            .map(|entry| format!("- {}: {}", entry.kind.as_str(), entry.label)),
    )
}

/// `stoppedDelegatedTasksNote`
pub(crate) fn stopped_tasks(tasks: &[&Subagent]) -> String {
    list(
        "Note: Stop on this thread also stopped these delegated tasks before they finished. They will not report back on their own, so check them with task_status and start again what you still need:",
        tasks.iter().map(|task| {
            let title = task.title.as_deref();
            let titled = title.and_then(|title| compact_label(title, MAX_LABEL));
            let name = if titled.is_some() { title } else { None };
            let suffix = format!(" (task {})", task.id);
            let label = label_with_id(name.unwrap_or(&task.prompt), "delegated task", &suffix);
            format!("- {label}")
        }),
    )
}

/// `stoppedPullRequestWatchesNote`
pub(crate) fn stopped_watches(links: &[&PullRequestLink]) -> String {
    list(
        "Note: Stop on this thread also stopped watching these pull requests. T3 Code will not wake you on their changes unless you call watch_pull_request again:",
        links
            .iter()
            .map(|link| format!("- #{} ({})", link.number, link.url)),
    )
}

/// Lengths are UTF-16 units, as upstream counts them.
fn compact_label(value: &str, max: usize) -> Option<String> {
    let mut text = String::new();
    for ch in value.chars() {
        if !js::is_js_whitespace(ch) {
            text.push(ch);
        } else if !text.ends_with(' ') {
            text.push(' ');
        }
    }
    let text = js::trim(&text);
    if text.is_empty() {
        return None;
    }
    if js::utf16_len(text) <= max {
        return Some(text.to_owned());
    }
    // Never half of a surrogate pair: a character that does not fit is left out.
    let mut units = 0;
    let kept = text.chars().take_while(|ch| {
        units += ch.len_utf16();
        units < max
    });
    Some(format!("{}…", kept.collect::<String>()))
}

/// Keeps the id whole whenever it fits (`labelWithId`).
fn label_with_id(name: &str, fallback: &str, suffix: &str) -> String {
    let budget = MAX_LABEL.saturating_sub(js::utf16_len(suffix));
    if budget < 2 {
        let whole = format!("{fallback}{suffix}");
        return compact_label(&whole, MAX_LABEL).unwrap_or_else(|| fallback.to_owned());
    }
    let label = compact_label(name, budget).or_else(|| compact_label(fallback, budget));
    format!("{}{suffix}", label.unwrap_or_default())
}

/// Runs of this provider thread whose Stop may have ended delegated tasks
/// (`stoppedRunIdsOnProviderThread`).
pub(crate) fn stopped_runs(runs: &[Run], provider_thread: &ProviderThreadId) -> Vec<RunId> {
    let stopped = runs.iter().filter(|run| {
        let cohort = run.delegated_completion.as_ref().and_then(Option::as_ref);
        run.provider_thread_id.as_ref() == Some(provider_thread)
            && run.status != RunStatus::RolledBack
            && cohort.is_some_and(|cohort| {
                cohort.disposition == Disposition::Stopped || cohort.reopened_after_stop.is_some()
            })
    });
    stopped.map(|run| run.id.clone()).collect()
}

/// When the last completed turn that could have carried a note was asked for.
/// `commands` are the messages of turns that take none.
fn last_told(
    records: &ThreadRecords,
    provider_thread: &ProviderThreadId,
    commands: &HashSet<MessageId>,
) -> Option<i64> {
    let completed: HashSet<_> = records
        .provider_turns
        .iter()
        .filter(|turn| turn.status == TurnStatus::Completed)
        .filter_map(|turn| turn.run_attempt_id.as_ref())
        .collect();
    let told: HashSet<_> = records
        .attempts
        .iter()
        .filter(|attempt| completed.contains(&attempt.id))
        .map(|attempt| &attempt.run_id)
        .collect();
    let runs = records.runs.iter().filter(|run| {
        run.provider_thread_id.as_ref() == Some(provider_thread)
            && run.status != RunStatus::RolledBack
            && !commands.contains(&run.user_message_id)
            && told.contains(&run.id)
    });
    runs.map(|run| run.requested_at.epoch_millis()).max()
}

/// Tasks a Stop interrupted, until a turn asked for after they ended completes
/// (`pendingStoppedDelegatedTasks`).
pub(crate) fn pending_stopped_tasks<'a>(
    records: &ThreadRecords,
    provider_thread: &ProviderThreadId,
    tasks: &'a [Subagent],
    commands: &HashSet<MessageId>,
) -> Vec<&'a Subagent> {
    let stopped = stopped_runs(&records.runs, provider_thread);
    if stopped.is_empty() {
        return Vec::new();
    }
    let told = last_told(records, provider_thread, commands);
    let pending = tasks.iter().filter(|task| {
        let delivery = task.completion_delivery.as_ref().and_then(Option::as_ref);
        let ended = task.completed_at.map(Timestamp::epoch_millis);
        task.origin == OrchestrationV2SubagentOrigin::AppOwned
            && task
                .run_id
                .as_ref()
                .is_some_and(|run| stopped.contains(run))
            && task.status == OrchestrationV2SubagentStatus::Interrupted
            && task.cancelled_run_id.is_none()
            && delivery.is_some_and(|delivery| delivery.state == DeliveryState::Disposed)
            && ended.is_some_and(|ended| told.is_none_or(|told| told <= ended))
    });
    pending.collect()
}

/// `pendingStoppedPullRequestWatches`
pub(crate) fn pending_stopped_watches<'a>(
    records: &'a ThreadRecords,
    provider_thread: &ProviderThreadId,
    commands: &HashSet<MessageId>,
) -> Vec<&'a PullRequestLink> {
    let links = records.thread.pull_requests.iter().flatten().flatten();
    let candidates: Vec<(&PullRequestLink, i64)> = links
        .filter(|link| {
            let state = link.snapshot.as_ref().map(|snapshot| snapshot.state);
            !matches!(link.watch, Some(Some(_)))
                && link.source != ThreadPullRequestLinkSource::StackDismissed
                && !matches!(
                    state,
                    Some(PullRequestState::Merged | PullRequestState::Closed)
                )
        })
        .filter_map(|link| {
            let ended = link.ended_watch.as_ref()?.as_ref()?;
            let stopped = ended.stopped_at.as_ref()?.as_ref()?;
            Some((link, Timestamp::parse(stopped).ok()?.epoch_millis()))
        })
        .collect();
    let earliest = records
        .runs
        .iter()
        .filter(|run| {
            run.provider_thread_id.as_ref() == Some(provider_thread)
                && run.status != RunStatus::RolledBack
        })
        .map(|run| run.requested_at.epoch_millis())
        .min();
    let (Some(earliest), false) = (earliest, candidates.is_empty()) else {
        return Vec::new();
    };
    let told = last_told(records, provider_thread, commands);
    candidates
        .into_iter()
        .filter(|(_, stopped)| earliest <= *stopped && told.is_none_or(|told| told <= *stopped))
        .map(|(link, _)| link)
        .collect()
}

/// Whether the server itself cut the turn before this one. The agent recorded
/// that as the user refusing its tool (`previousTurnInterruptedOnFailure`).
pub(crate) fn cut_by_server(records: &ThreadRecords, run: &Run) -> bool {
    let others = records.runs.iter().filter(|other| other.id != run.id);
    let previous = latest_started_run(others, run.provider_thread_id.as_ref());
    previous.is_some_and(|previous| {
        let attempt = previous.active_attempt_id.as_ref();
        previous.status == RunStatus::Failed
            && latest_turn_of_attempt(&records.provider_turns, attempt)
                .is_some_and(|turn| turn.status == TurnStatus::Interrupted)
    })
}

fn work_of(run: &Run) -> &[Work] {
    let work = run.restart_cancelled_background_work.as_ref();
    work.and_then(Option::as_deref).unwrap_or_default()
}

fn continues(run: &Run) -> Option<&RunId> {
    run.restart_continuation_of_run_id.as_ref()?.as_ref()
}

/// Which runs continue after a restart with a note, not by resuming natively.
/// Built once, as long threads have many runs (`continuationLookup`).
struct Continuations<'a> {
    runs: HashMap<&'a RunId, &'a Run>,
    completed_attempts: HashSet<&'a RunAttemptId>,
    completed_runs: HashSet<&'a RunId>,
}

impl<'a> Continuations<'a> {
    fn new(records: &'a ThreadRecords) -> Self {
        let completed_attempts: HashSet<_> = records
            .provider_turns
            .iter()
            .filter(|turn| turn.status == TurnStatus::Completed)
            .filter_map(|turn| turn.run_attempt_id.as_ref())
            .collect();
        let completed_runs = records
            .attempts
            .iter()
            .filter(|attempt| completed_attempts.contains(&attempt.id))
            .map(|attempt| &attempt.run_id)
            .collect();
        Self {
            runs: records.runs.iter().map(|run| (&run.id, run)).collect(),
            completed_attempts,
            completed_runs,
        }
    }

    /// `isNoteContinuation`: work was lost on the way to this run.
    fn has_note(&self, run: &Run) -> bool {
        let mut current = match continues(run).and_then(|id| self.runs.get(id)) {
            Some(source) => *source,
            None => return false,
        };
        let mut visited = HashSet::from([&current.id]);
        loop {
            if !work_of(current).is_empty() {
                return true;
            }
            let attempt = current.active_attempt_id.as_ref();
            if self.completed_runs.contains(&current.id)
                || attempt.is_some_and(|id| self.completed_attempts.contains(id))
            {
                return false;
            }
            match continues(current).and_then(|id| self.runs.get(id)) {
                Some(previous) if visited.insert(&previous.id) => current = previous,
                _ => return false,
            }
        }
    }
}

/// `isRestartNoteContinuation`
pub(crate) fn continues_with_note(records: &ThreadRecords, run: &Run) -> bool {
    continues(run).is_some() && Continuations::new(records).has_note(run)
}

/// Work that a restart cancelled and no completed turn has been told about
/// (`pendingRestartCancelledBackgroundWork`).
pub(crate) fn pending_cancelled_work(
    records: &ThreadRecords,
    run: &Run,
    provider_thread: &ProviderThreadId,
    commands: &HashSet<MessageId>,
) -> Vec<Work> {
    if continues(run).is_some() {
        return Vec::new();
    }
    let same_thread = || {
        let runs = records.runs.iter();
        runs.filter(|run| run.provider_thread_id.as_ref() == Some(provider_thread))
    };
    let sources: Vec<&Run> = same_thread()
        .filter(|source| !work_of(source).is_empty() && ran_after(run, source))
        .collect();
    if sources.is_empty() || commands.contains(&run.user_message_id) {
        return Vec::new();
    }
    let told: HashSet<_> = records
        .provider_turns
        .iter()
        .filter(|turn| {
            turn.provider_thread_id == *provider_thread && turn.status == TurnStatus::Completed
        })
        .filter_map(|turn| turn.run_attempt_id.as_ref())
        .collect();
    let told_attempts = || {
        let attempts = records.attempts.iter();
        attempts.filter(|attempt| told.contains(&attempt.id))
    };
    // A steer's new attempt does not repeat what an earlier one said.
    if told_attempts().any(|attempt| {
        attempt.run_id == run.id && Some(&attempt.id) != run.active_attempt_id.as_ref()
    }) {
        return Vec::new();
    }
    let told_runs: HashSet<_> = told_attempts().map(|attempt| &attempt.run_id).collect();
    let continuations = Continuations::new(records);
    let prompted = same_thread().filter(|candidate| {
        let attempt = candidate.active_attempt_id.as_ref();
        candidate.id != run.id
            && candidate.status != RunStatus::RolledBack
            && attempt.is_some_and(|id| told.contains(id) || told_runs.contains(&candidate.id))
            && !commands.contains(&candidate.user_message_id)
            && (continues(candidate).is_none() || continuations.has_note(candidate))
    });
    let latest = prompted.reduce(|latest, run| if ran_after(run, latest) { run } else { latest });
    let pending = sources
        .into_iter()
        .filter(|source| latest.is_none_or(|latest| !ran_after(latest, source)));
    merge(pending.flat_map(work_of))
}

/// `mergeRestartCancelledBackgroundWork`: the first entry of each identity.
fn merge<'a>(work: impl Iterator<Item = &'a Work>) -> Vec<Work> {
    let mut seen = HashSet::new();
    work.filter(|entry| seen.insert(identity(entry)))
        .cloned()
        .collect()
}

fn identity(work: &Work) -> String {
    let id = work.id.as_ref().and_then(Option::as_deref);
    let kind = work.kind.as_str();
    match id {
        None => format!("label:{kind}:{}", work.label),
        Some(id) if kind != "subagent" => format!("work:{id}"),
        Some(id) => format!(
            "subagent:{}",
            codex_child(id).unwrap_or_else(|| id.to_owned())
        ),
    }
}

/// Older Codex records stored the turn item of `<call id>:<child thread id>`.
fn codex_child(id: &str) -> Option<String> {
    let rest = id.strip_prefix("turn-item:provider:codex:native-item:")?;
    let (call, child) = rest.split_once("%3A")?;
    let word = |ch: char| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';
    let whole =
        !call.is_empty() && !call.contains(':') && !child.is_empty() && child.chars().all(word);
    whole.then(|| format!("resume:codex:{child}"))
}
