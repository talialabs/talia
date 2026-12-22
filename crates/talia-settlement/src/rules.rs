//! Which threads count as quiet, as pure functions of what is stored about them
//! (the top of `ThreadSettlementService.ts`, `isSnoozed` of
//! `ProjectionStore.ts`). Times are milliseconds since 1970.

use talia_contracts::{
    OrchestrationV2AppThreadSettledOverride as Settled, PullRequestState, ThreadLinkedPullRequest,
    ThreadPullRequestLinkSource as Source,
};
use talia_model::{
    PendingBackgroundTask, ProjectId, PullRequestLink, RunId, RunStatus, ServerSettings,
};

use crate::links;

pub const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

/// How long a sent message may wait for its run before it no longer counts
/// (`QUEUED_TURN_START_GRACE_MS`).
pub const QUEUED_TURN_START_GRACE_MS: i64 = 2 * 60 * 1_000;

/// What the settlement decisions read of a thread
/// (`ProjectionSettlementCandidate`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub created_at: i64,
    pub archived: bool,
    pub settled_override: Option<Settled>,
    pub pinned: bool,
    pub auto_settle_disabled: bool,
    pub snoozed_until: Option<i64>,
    pub snoozed_at: Option<i64>,
    pub last_snooze_wake_at: Option<i64>,
    pub latest_run_id: Option<RunId>,
    /// `None` for a thread without a run (`idle`).
    pub latest_status: Option<RunStatus>,
    pub latest_run_requested_at: Option<i64>,
    pub latest_run_started_at: Option<i64>,
    pub latest_run_completed_at: Option<i64>,
    pub latest_user_message_at: Option<i64>,
    /// The latest message a user or an agent's tool sent; wakes of the server
    /// do not count.
    pub latest_resuming_message_at: Option<i64>,
    /// Some run is still active.
    pub activity_run: bool,
    pub pending_request: Option<PendingRequest>,
    pub pending_background_tasks: Vec<PendingBackgroundTask>,
    pub pending_guest_messages: u64,
    pub pull_requests: Vec<PullRequestLink>,
    pub linked_pull_request: Option<ThreadLinkedPullRequest>,
    pub branch_pull_request: Option<ThreadLinkedPullRequest>,
}

/// A question or approval that waits for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingRequest {
    pub user_input: bool,
    pub created_at: i64,
}

/// How a pull request ended, as a link or the host says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub state: PullRequestState,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
}

/// The settings that decide, for one project.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Policy {
    /// `None` never settles a thread for being idle.
    pub after_days: Option<f64>,
    pub on_merge: bool,
    pub keep_pull_requests: bool,
}

/// `resolveProjectSettings(settings, projectId)` for the three keys.
pub fn policy(settings: &ServerSettings, project: &ProjectId) -> Policy {
    let overrides = settings.project_settings_overrides.get(project);
    Policy {
        after_days: overrides
            .and_then(|o| o.sidebar_auto_settle_after_days)
            .unwrap_or(settings.sidebar_auto_settle_after_days)
            .map(talia_contracts::Number::get),
        on_merge: overrides
            .and_then(|o| o.sidebar_auto_settle_on_merge)
            .unwrap_or(settings.sidebar_auto_settle_on_merge),
        keep_pull_requests: overrides
            .and_then(|o| o.sidebar_auto_settle_keep_pull_requests)
            .unwrap_or(settings.sidebar_auto_settle_keep_pull_requests),
    }
}

/// Whether any project can have threads settled by idleness or a merge
/// (`autoSettlementConfigured`).
pub fn configured(settings: &ServerSettings) -> bool {
    settings.sidebar_auto_settle_on_merge
        || settings.sidebar_auto_settle_after_days.is_some()
        || settings.project_settings_overrides.values().any(|entry| {
            entry.sidebar_auto_settle_on_merge == Some(true)
                || matches!(entry.sidebar_auto_settle_after_days, Some(Some(_)))
        })
}

/// Changes when a setting of settlement changes (`autoSettlementSettingsKey`).
pub fn settings_key(settings: &ServerSettings) -> String {
    let mut projects: Vec<String> = settings
        .project_settings_overrides
        .iter()
        .filter(|(_, entry)| {
            entry.sidebar_auto_settle_on_merge.is_some()
                || entry.sidebar_auto_settle_after_days.is_some()
                || entry.sidebar_auto_settle_keep_pull_requests.is_some()
        })
        .map(|(project, entry)| {
            format!(
                "{project}:{:?}:{:?}:{:?}",
                entry.sidebar_auto_settle_on_merge,
                entry.sidebar_auto_settle_after_days,
                entry.sidebar_auto_settle_keep_pull_requests,
            )
        })
        .collect();
    projects.sort();
    format!(
        "{}:{:?}:{}:{projects:?}",
        settings.sidebar_auto_settle_on_merge,
        settings.sidebar_auto_settle_after_days,
        settings.sidebar_auto_settle_keep_pull_requests,
    )
}

fn latest(values: &[Option<i64>]) -> Option<i64> {
    values.iter().flatten().max().copied()
}

pub(crate) fn activity_at(thread: &Facts) -> i64 {
    latest(&[
        thread.latest_user_message_at,
        thread.latest_run_requested_at,
        thread.latest_run_started_at,
        thread.latest_run_completed_at,
    ])
    .unwrap_or(thread.created_at)
}

/// A message that was just sent and whose run has not been made yet
/// (`threadHasQueuedTurnStart`).
pub fn has_queued_turn_start(thread: &Facts, now: i64) -> bool {
    let Some(message_at) = thread.latest_user_message_at else {
        return false;
    };
    if thread.latest_status == Some(RunStatus::Failed) {
        return false;
    }
    if (now - message_at).abs() > QUEUED_TURN_START_GRACE_MS {
        return false;
    }
    if thread.latest_run_id.is_none() {
        return true;
    }
    [
        thread.latest_run_requested_at,
        thread.latest_run_started_at,
        thread.latest_run_completed_at,
    ]
    .iter()
    .all(|value| value.is_none_or(|at| at < message_at))
}

/// Whether the snooze still holds, as the sidebar decides it (`isSnoozed`).
pub fn is_snoozed(thread: &Facts, now: i64) -> bool {
    let Some(until) = thread.snoozed_until else {
        return false;
    };
    if until <= now || thread.pending_guest_messages > 0 {
        return false;
    }
    if let Some(request) = &thread.pending_request
        && (!request.user_input
            || thread
                .snoozed_at
                .is_none_or(|snoozed| request.created_at > snoozed))
    {
        return false;
    }
    let woke_on_error = thread.latest_status == Some(RunStatus::Failed)
        && thread.snoozed_at.is_none_or(|snoozed| {
            thread
                .latest_run_completed_at
                .is_some_and(|completed| completed > snoozed)
        });
    !woke_on_error
}

/// Whether nothing about the thread itself holds it open
/// (`isAutoSettlementCandidate`).
pub fn is_candidate(thread: &Facts, now: i64) -> bool {
    if thread.archived || thread.settled_override == Some(Settled::Settled) {
        return false;
    }
    if thread.settled_override == Some(Settled::Active)
        && (thread.snoozed_at.is_none() || !is_snoozed(thread, now))
    {
        return false;
    }
    if thread.pinned
        || thread.auto_settle_disabled
        || thread.pending_request.is_some()
        // A guest is waiting on the owner; settling would hide the request.
        || thread.pending_guest_messages > 0
        || thread.activity_run
    {
        return false;
    }
    if talia_rules::background_work_holds_completion(&thread.pending_background_tasks) {
        return false;
    }
    // Settling ends a watch, which would silently drop a reviewer's comments.
    if thread.pending_background_tasks.iter().any(is_watch_task) {
        return false;
    }
    !has_queued_turn_start(thread, now)
}

fn is_watch_task(task: &PendingBackgroundTask) -> bool {
    let value = serde_json::to_value(task).unwrap_or_default();
    value["taskId"]
        .as_str()
        .is_some_and(talia_rules::is_pull_request_watch_task)
}

fn pull_request_settles(thread: &Facts, outcome: &Outcome, on_merge: bool) -> bool {
    let terminal_at = match outcome.state {
        PullRequestState::Closed => &outcome.closed_at,
        PullRequestState::Merged if on_merge => &outcome.merged_at,
        _ => return false,
    };
    let Some(at) = terminal_at.as_deref().and_then(links::parse_ms) else {
        return false;
    };
    let user_anchor = latest(&[
        Some(thread.created_at),
        thread.latest_resuming_message_at,
        thread
            .snoozed_at
            .filter(|_| thread.settled_override == Some(Settled::Active)),
    ]);
    user_anchor.is_some_and(|anchor| at >= anchor)
}

/// When a linked pull request merged or closed; `i64::MIN` if it has not.
fn terminal_at(link: &PullRequestLink) -> i64 {
    let Some(snapshot) = &link.snapshot else {
        return i64::MIN;
    };
    let value = if snapshot.state == PullRequestState::Merged {
        links::given(&snapshot.merged_at)
    } else {
        links::given(&snapshot.closed_at)
    };
    value.and_then(|at| links::parse_ms(at)).unwrap_or(i64::MIN)
}

/// Without the links added after the merge or close: they record finished work,
/// not an outcome the thread awaits (`settlementPullRequestLinks`).
fn settlement_links(thread: &Facts) -> Vec<PullRequestLink> {
    links::visible(&thread.pull_requests)
        .into_iter()
        .filter(|link| {
            if links::is_open(link) {
                return true;
            }
            links::parse_ms(&link.linked_at).is_none_or(|linked| terminal_at(link) >= linked)
        })
        .cloned()
        .collect()
}

fn owns<'a>(thread: &Facts) -> impl Fn(&PullRequestLink) -> bool + 'a {
    let branch = thread.branch_pull_request.as_ref().map(links::linked_key);
    move |link| {
        matches!(link.source, Source::Created | Source::Manual)
            || matches!(link.review_target, Some(Some(true)))
            || branch
                .as_ref()
                .is_some_and(|branch| links::link_key(link) == *branch)
    }
}

/// The outcome of the thread's own pull request that ended last
/// (`latestOwnedPullRequest`). Agents also link ones they handle elsewhere.
fn latest_owned(thread: &Facts, linked: &[PullRequestLink]) -> Option<Outcome> {
    let owns = owns(thread);
    if !linked.iter().any(&owns) {
        return None;
    }
    let candidates: Vec<&PullRequestLink> = if linked.iter().all(&owns) {
        linked.iter().collect()
    } else {
        links::chains(linked)
            .into_iter()
            .filter(|layers| layers.iter().any(|layer| owns(layer)))
            .flatten()
            .collect()
    };
    let mut best: Option<&PullRequestLink> = None;
    for candidate in candidates {
        if best.is_none_or(|current| terminal_at(candidate) > terminal_at(current)) {
            best = Some(candidate);
        }
    }
    best.and_then(|link| link.snapshot.as_ref())
        .map(|snapshot| Outcome {
            state: snapshot.state,
            closed_at: links::given(&snapshot.closed_at).cloned(),
            merged_at: links::given(&snapshot.merged_at).cloned(),
        })
}

/// Whether the branch's pull request still has to be asked for
/// (`needsPullRequestLookup`).
pub fn needs_pull_request_lookup(thread: &Facts) -> bool {
    let visible = links::visible(&thread.pull_requests);
    if visible.is_empty() {
        return true;
    }
    // A legacy link the time check excluded is never looked up again.
    if thread.linked_pull_request.is_some() {
        return false;
    }
    let owns = owns(thread);
    visible
        .iter()
        .all(|link| !links::is_open(link) && !owns(link))
}

/// The time the thread counts as settled, `None` while it stays open
/// (`resolveAutoSettlementAt`).
pub fn settlement_at(
    thread: &Facts,
    pull_request: Option<&Outcome>,
    now: i64,
    policy: Policy,
) -> Option<i64> {
    let linked = settlement_links(thread);
    // While a link is open or unread the pull request may not have finished, so
    // only idleness can settle.
    let unfinished = linked.iter().any(links::is_open);
    let owned = (!unfinished && !linked.is_empty())
        .then(|| latest_owned(thread, &linked))
        .flatten();
    let pull_request = if unfinished {
        None
    } else {
        owned.as_ref().or(pull_request)
    };
    if !is_candidate(thread, now) {
        return None;
    }
    let activity = activity_at(thread);
    if pull_request.is_some_and(|outcome| pull_request_settles(thread, outcome, policy.on_merge)) {
        return Some(activity);
    }
    // A snooze puts off settling for idleness only; a finished pull request
    // still settles the thread.
    if is_snoozed(thread, now) {
        return None;
    }
    let has_pull_request = !linked.is_empty()
        || pull_request.is_some()
        || thread.linked_pull_request.is_some()
        || thread.branch_pull_request.is_some();
    if policy.keep_pull_requests && has_pull_request {
        return None;
    }
    let days = policy.after_days?;
    let timer_wake = thread.snoozed_until.filter(|until| *until <= now);
    let idle_since =
        latest(&[Some(activity), thread.last_snooze_wake_at, timer_wake]).unwrap_or(activity);
    #[expect(
        clippy::cast_precision_loss,
        reason = "milliseconds of this century are exact in a double"
    )]
    let quiet = (idle_since as f64) < now as f64 - days * DAY_MS as f64;
    quiet.then_some(idle_since)
}
