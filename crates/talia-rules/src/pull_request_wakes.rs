//! Queued wakes about watched pull requests: which are stale, and which wait
//! for a fresh read (`Orchestrator.ts`).
//!
//! Two links name one pull request when host, repository and number match
//! without regard to case. Upstream also reads each forge's URL forms; the
//! crate that builds pull request links has to add that here.

use talia_contracts::{
    OrchestrationV2NotificationSource as Source,
    OrchestrationV2NotificationSourceMonitor as MonitorSource,
    OrchestrationV2NotificationSourceMonitorPullRequest as Stamp,
    OrchestrationV2NotificationSourceMonitorPullRequestSection as Section,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome, PullRequestState,
    ThreadLinkedPullRequest, ThreadPullRequestLinkSource as LinkSource,
    ThreadPullRequestWatch as Watch, TrimmedNonEmptyString,
};
use talia_model::{Message, PullRequestLink, Run, Thread, ThreadRecords};
use talia_prims::js;

use crate::usage::date_parse;

struct Key {
    host: String,
    repository: String,
    number: u64,
}

impl Key {
    fn new(host: &str, repository: &str, number: u64) -> Self {
        let normal = |text: &str| js::to_lower_case(js::trim(text));
        Self {
            host: normal(host),
            repository: normal(repository),
            number,
        }
    }

    fn matches(&self, stamp: &Stamp) -> bool {
        let other = Self::new(&stamp.host, &stamp.repository, stamp.number);
        self.number == other.number
            && self.host == other.host
            && self.repository == other.repository
    }
}

/// What the checks here read of a link.
struct Link<'a> {
    key: Key,
    dismissed: bool,
    watch: Option<&'a Watch>,
    ended_watch: Option<&'a Watch>,
    state: Option<PullRequestState>,
    synced_at: Option<&'a str>,
}

impl<'a> Link<'a> {
    fn of(link: &'a PullRequestLink) -> Self {
        Self {
            key: Key::new(&link.host, &link.repository, link.number),
            dismissed: link.source == LinkSource::StackDismissed,
            watch: link.watch.as_ref().and_then(Option::as_ref),
            ended_watch: link.ended_watch.as_ref().and_then(Option::as_ref),
            state: link.snapshot.as_ref().map(|snapshot| snapshot.state),
            synced_at: link
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.synced_at.as_str()),
        }
    }

    /// The one link of a thread stored before threads had a list of them.
    fn legacy(linked: &ThreadLinkedPullRequest) -> Self {
        let host = linked
            .url
            .split_once("://")
            .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
            .map(|authority| authority.rsplit('@').next().unwrap_or(authority))
            .map(|authority| authority.split(':').next().unwrap_or(authority))
            .filter(|host| !host.is_empty())
            .unwrap_or("unknown");
        Self {
            key: Key::new(host, &linked.repository, linked.number),
            dismissed: false,
            watch: None,
            ended_watch: None,
            state: None,
            synced_at: None,
        }
    }
}

/// `threadPullRequestsOf`.
fn links_of(thread: &Thread) -> Vec<Link<'_>> {
    match &thread.pull_requests {
        Some(Some(links)) => links.iter().map(Link::of).collect(),
        _ => thread
            .linked_pull_request
            .as_ref()
            .and_then(Option::as_ref)
            .map(Link::legacy)
            .into_iter()
            .collect(),
    }
}

fn monitor_source(message: &Message) -> Option<&MonitorSource> {
    match &message.notification.as_ref()?.as_ref()?.source {
        Source::Monitor(source) => Some(source),
        _ => None,
    }
}

/// The pull requests a monitor's wake is about (`monitorPullRequestStamps`).
fn stamps_of(message: &Message) -> Vec<&Stamp> {
    let Some(source) = monitor_source(message) else {
        return Vec::new();
    };
    let Some(Some(first)) = &source.pull_request else {
        return Vec::new();
    };
    let mut stamps = vec![first];
    if let Some(Some(others)) = &source.other_pull_requests {
        stamps.extend(others);
    }
    stamps
}

fn run_message<'a>(records: &'a ThreadRecords, run: &Run) -> Option<&'a Message> {
    records
        .messages
        .iter()
        .find(|message| message.id == run.user_message_id)
}

fn snapshot_ends_watch(link: &Link, watch_started_at: &str) -> bool {
    match link.state {
        Some(PullRequestState::Merged) => true,
        // A restarted watch can see a closed snapshot from before the pull
        // request reopened.
        Some(PullRequestState::Closed) => link
            .synced_at
            .and_then(date_parse)
            .zip(date_parse(watch_started_at))
            .is_some_and(|(synced, started)| synced >= started),
        _ => false,
    }
}

fn is_stale(records: &ThreadRecords, stamp: &Stamp) -> bool {
    let links = links_of(&records.thread);
    let Some(link) = links
        .iter()
        .find(|link| !link.dismissed && link.key.matches(stamp))
    else {
        return true;
    };
    if stamp.watch_ended == Some(Some(true)) {
        // The final notice outlives its watch, but a replacement watch
        // supersedes it.
        let latest = link.watch.or(link.ended_watch);
        return latest.map(|watch| watch.started_at.as_str()) != Some(&stamp.watch_started_at);
    }
    let Some(watch) = link.watch else {
        // A watch the server ended with a final notice still owes the wakes it
        // queued before it.
        let ended_with_notice = records.messages.iter().any(|message| {
            stamps_of(message).iter().any(|ending| {
                ending.watch_ended == Some(Some(true))
                    && ending.watch_started_at == stamp.watch_started_at
                    && Key::new(&ending.host, &ending.repository, ending.number).matches(stamp)
            })
        });
        return !ended_with_notice
            || link.ended_watch.map(|watch| watch.started_at.as_str())
                != Some(&stamp.watch_started_at)
            || snapshot_ends_watch(link, &stamp.watch_started_at);
    };
    watch.started_at != stamp.watch_started_at
        || (stamp.head_sha.is_some() && watch.head_sha != stamp.head_sha)
        || snapshot_ends_watch(link, &watch.started_at)
}

/// A push cleared the answer of every watch this wake names, and none has read
/// its new head yet (`pullRequestWatchWakeAwaitsRead`). Needs `messages`.
#[must_use]
pub fn pull_request_watch_wake_awaits_read(records: &ThreadRecords, run: &Run) -> bool {
    let Some(message) = run_message(records, run) else {
        return false;
    };
    // Sections already stale are dropped when the wake starts, so only the
    // others decide.
    let mut current = stamps_of(message);
    current.retain(|stamp| !is_stale(records, stamp));
    let links = links_of(&records.thread);
    !current.is_empty()
        && current.iter().all(|stamp| {
            // A wake with remarks has no head, since a push does not make its
            // news stale.
            stamp.head_sha.is_some()
                && stamp.watch_ended != Some(Some(true))
                && links.iter().any(|link| {
                    !link.dismissed
                        && link.key.matches(stamp)
                        && link.watch.is_some_and(|watch| {
                            watch.started_at == stamp.watch_started_at
                                && !matches!(watch.checks_pending, Some(Some(_)))
                        })
                })
        })
}

/// Every pull request the queued wake names has since moved on
/// (`isStalePullRequestWatchWake`). Needs `messages`.
#[must_use]
pub fn is_stale_pull_request_watch_wake(records: &ThreadRecords, run: &Run) -> bool {
    let stamps = run_message(records, run).map(stamps_of).unwrap_or_default();
    !stamps.is_empty() && stamps.iter().all(|stamp| is_stale(records, stamp))
}

/// What ends a wake of a watch that goes on (`pullRequestWatch.ts`).
pub const PULL_REQUEST_WATCHING_CLOSING: &str = "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and talia wakes you on the next change. When you hand the work back to the user, call unwatch_pull_request first so the thread returns to their inbox.";
const WATCHING_CLOSING_PLURAL: &str = "Look into each item and act on it as your task requires. Each PR talia still watches stays linked and watched, so do not link, watch, or list them again. End your turn when you are done, and talia wakes you on the next change. When you hand the work back to the user, call unwatch_pull_request for each first so the thread returns to their inbox.";

/// A queued wake covering several pull requests, rebuilt from the ones still
/// current, or `None` when it needs no change
/// (`currentPullRequestWatchWake`). Needs `messages`.
#[must_use]
pub fn current_pull_request_watch_wake(records: &ThreadRecords, run: &Run) -> Option<Message> {
    let message = run_message(records, run)?;
    let stamps = stamps_of(message);
    if stamps.len() < 2 {
        return None;
    }
    let current: Vec<&Stamp> = stamps
        .iter()
        .copied()
        .filter(|stamp| !is_stale(records, stamp))
        .collect();
    let first = *current.first()?;
    let rest = &current[1..];
    if rest.len() == stamps.len() - 1 {
        return None;
    }
    let sections: Vec<&Section> = current
        .iter()
        .filter_map(|stamp| stamp.section.as_ref().and_then(Option::as_ref))
        .collect();
    if sections.len() != current.len() {
        return None;
    }
    let (text, outcome, summary) = combine_pull_request_watch_wakes(&sections)?;

    let mut rebuilt = message.clone();
    rebuilt.text = text;
    let mut notification = message.notification.clone()??;
    let mut source = monitor_source(message)?.clone();
    source.pull_request = Some(Some(if rest.is_empty() {
        Stamp {
            section: None,
            ..first.clone()
        }
    } else {
        first.clone()
    }));
    source.other_pull_requests =
        (!rest.is_empty()).then(|| Some(rest.iter().map(|stamp| (*stamp).clone()).collect()));
    notification.source = Source::Monitor(source);
    notification.outcome = outcome;
    notification.summary = summary;
    // The rebuilt notification says nothing about a source run or details.
    notification.source_run_id = None;
    notification.detail = None;
    rebuilt.notification = Some(Some(notification));
    Some(rebuilt)
}

/// One wake for news on several pull requests, with the closing instructions
/// said once (`pullRequestWatch.ts`, `combinePullRequestWatchWakes`).
#[must_use]
pub fn combine_pull_request_watch_wakes(
    sections: &[&Section],
) -> Option<(String, Outcome, TrimmedNonEmptyString)> {
    if let [only] = sections {
        return Some((only.text.clone(), only.outcome, only.summary.clone()));
    }
    let closing = format!("\n\n{PULL_REQUEST_WATCHING_CLOSING}");
    // A wake that was queued before the agents were told of talia by its name.
    let older = closing.replace("talia wakes", "T3 Code wakes");
    let mut watching = false;
    let mut parts: Vec<&str> = sections
        .iter()
        .map(|section| {
            let text = section.text.as_str();
            let ending = [&closing, &older]
                .into_iter()
                .find_map(|closing| text.strip_suffix(closing.as_str()));
            watching |= ending.is_some();
            ending.unwrap_or(text)
        })
        .collect();
    if watching {
        parts.push(WATCHING_CLOSING_PLURAL);
    }
    let outcome = if sections.iter().any(|s| s.outcome == Outcome::Failed) {
        Outcome::Failed
    } else if sections.iter().all(|s| s.outcome == Outcome::Completed) {
        Outcome::Completed
    } else {
        Outcome::Updated
    };
    let summary: Vec<&str> = sections.iter().map(|s| s.summary.as_str()).collect();
    Some((
        parts.join("\n\n"),
        outcome,
        TrimmedNonEmptyString::new(summary.join("; ")).ok()?,
    ))
}
