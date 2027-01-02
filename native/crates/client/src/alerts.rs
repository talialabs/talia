//! Being told that a turn ended, failed, or waits for the user: when to say so, and what.
//!
//! The web app's `ThreadNotificationCoordinator` and its `.logic.ts`, with what they stand on:
//! `resolveThreadListStatus`, `presentThreadShell`, the roll-up of what subagents and side chats
//! ask (`pendingSubagentRequestsByThread`) and `effectiveSnoozed`. All of it is pure: the time is
//! given, and nothing here shows anything.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::notices::spoken;
use crate::shell::ThreadRow;
use crate::store::Store;
use crate::time::{Millis, millis, optional};
use crate::wire::Thread;

/// A completion by a progress wake waits this long: a final wake can start right after one
/// (`RELEASED_COMPLETION_GRACE_MS`).
pub const GRACE: Millis = 5_000;

/// What of a thread decides whether it is worth telling.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    status: String,
    latest_run: Option<String>,
    /// The run at work, which can be older than a queued run that was cancelled.
    active_run: Option<String>,
    activity_status: Option<Option<String>>,
    blocked_on_wait: bool,
    error_class: Option<String>,
    request: Option<Request>,
    /// Work in the background that holds the run's end (`backgroundWorkHoldsCompletion`).
    held: bool,
    /// Background work waits for something only the user can do.
    user_action: bool,
    /// When the newest of an open question and such a wait began.
    asked_at: Option<Millis>,
    /// A monitor, not a watch of a pull request, is running.
    monitor: bool,
    guests: u64,
    requested_at: Option<Millis>,
    completed_at: Option<Millis>,
    updated_at: Option<Millis>,
    visited_at: Option<Millis>,
    stop_requested: bool,
    quiet: bool,
    background_wake: bool,
    snoozed_until: Option<Millis>,
    snoozed_at: Option<Millis>,
    parent: Option<String>,
    subagent: bool,
    side_chat: bool,
    workflow_step: bool,
    /// It writes a report, which the box of the reports tells of.
    report: bool,
    /// A subagent that its provider runs, which asks on its parent.
    provider_native: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Request {
    id: String,
    kind: String,
    created_at: Option<Millis>,
    user_only: bool,
}

impl Facts {
    /// Its run only waits on a thread.
    #[must_use]
    pub fn blocked_on_wait(&self) -> bool {
        self.blocked_on_wait
    }

    #[must_use]
    pub fn of(thread: &Thread) -> Self {
        let tasks = &thread.pending_background_tasks;
        let request = thread.pending_runtime_request.as_ref().map(|one| Request {
            id: one.id.clone(),
            kind: one.kind.clone(),
            created_at: optional(one.created_at.as_ref()),
            user_only: one.user_only,
        });
        let asked_at = request
            .as_ref()
            .filter(|one| one.kind == "user_input")
            .and_then(|one| one.created_at);
        let waits = tasks.iter().filter(|task| task.needs_user_action);
        let asked_at = waits
            .filter_map(|task| optional(task.needs_user_action_at.as_ref()))
            .fold(asked_at, |newest, at| newest.max(Some(at)));
        let ended = matches!(
            thread.status.as_str(),
            "idle" | "completed" | "failed" | "interrupted" | "cancelled"
        );
        let updated_at = millis(&thread.updated_at);
        let lineage = &thread.lineage;
        let subagent = lineage.relationship_to_parent.as_deref() == Some("subagent");
        Self {
            status: thread.status.clone(),
            latest_run: thread.latest_run_id.clone(),
            active_run: thread.active_run_id.clone(),
            activity_status: thread.activity_run_status.clone(),
            blocked_on_wait: thread.blocked_on_thread_wait,
            error_class: thread.last_error_class.clone(),
            request,
            held: tasks.iter().any(|task| {
                task.awaited || matches!(task.kind.as_str(), "subagent" | "background_task")
            }),
            user_action: tasks.iter().any(|task| task.needs_user_action),
            asked_at,
            monitor: tasks.iter().any(|task| {
                task.kind == "monitor" && !task.task_id.starts_with("pull-request-watch:")
            }),
            guests: thread.pending_guest_message_count,
            requested_at: optional(thread.latest_run_requested_at.as_ref()),
            completed_at: optional(thread.latest_run_completed_at.as_ref())
                .or(updated_at.filter(|_| ended)),
            updated_at,
            visited_at: optional(thread.last_visited_at.as_ref()),
            stop_requested: thread.latest_run_stop_requested,
            quiet: thread.latest_run_quiet,
            background_wake: thread.latest_run_background_wake,
            snoozed_until: optional(thread.snoozed_until.as_ref()),
            snoozed_at: optional(thread.snoozed_at.as_ref()),
            parent: lineage.parent_thread_id.clone(),
            subagent,
            side_chat: lineage.side_chat == Some(true),
            workflow_step: lineage.workflow_step == Some(true),
            report: crate::report_box::is_report(&thread.id),
            provider_native: subagent && thread.creation_source.as_deref() == Some("provider"),
        }
    }

    /// When the latest run ended, or a thread that says nothing of it was last written.
    pub(crate) fn completed_at(&self) -> Option<Millis> {
        self.completed_at
    }

    pub(crate) fn has_run(&self) -> bool {
        self.latest_run.is_some()
    }

    /// Takes over when `other` was last written.
    pub(crate) fn wrote_like(&mut self, other: &Self) {
        self.updated_at = other.updated_at;
    }

    pub(crate) fn updated_at(&self) -> Option<Millis> {
        self.updated_at
    }

    pub(crate) fn visited_at(&self) -> Option<Millis> {
        self.visited_at
    }

    pub(crate) fn visit(&mut self, at: Millis) {
        self.visited_at = Some(at);
    }

    /// The user ended its snooze.
    pub(crate) fn end_snooze(&mut self) {
        (self.snoozed_until, self.snoozed_at) = (None, None);
    }

    /// Whether its latest run ended with something that can be not seen (`hasUnseenCompletion`).
    pub(crate) fn has_result(&self) -> bool {
        let stopped = matches!(self.run_status(), None | Some("interrupted" | "cancelled"));
        !stopped && !self.quiet
    }

    /// When the newest of an open question and of the waits for something only the user can do
    /// began (`pendingUserInputAt`).
    pub(crate) fn asked_at(&self) -> Option<Millis> {
        self.asked_at
    }

    /// How many messages of guests wait for the user.
    #[must_use]
    pub fn guests(&self) -> u64 {
        self.guests
    }

    /// What its own open request is, and since when.
    pub(crate) fn request(&self) -> Option<(&str, Option<Millis>)> {
        let request = self.request.as_ref()?;
        Some((&request.kind, request.created_at))
    }

    /// Whether it asks the user for something itself, by a request or by such a wait.
    pub(crate) fn asks_itself(&self) -> bool {
        self.asks().is_some() || self.user_action
    }

    /// Since when a thread that was snoozed is back (`threadWokeAt`). `below` is whether a subagent
    /// or a side chat of it asks.
    pub(crate) fn woke_at(&self, below: bool, now: Millis) -> Option<Millis> {
        let until = self.snoozed_until?;
        if raised_hand(self, below.then_some(Asks::Input)) {
            return self.raised_at();
        }
        (until <= now).then_some(until)
    }

    /// Work in the background that holds the run's end.
    pub(crate) fn held(&self) -> bool {
        self.held
    }

    /// The newest run and how it stands, as the server writes it.
    #[must_use]
    pub fn run(&self) -> (Option<&str>, Option<&str>) {
        (self.latest_run.as_deref(), self.run_status())
    }

    /// Whether the server says that `run` is at work. While a message waits in the queue the newest
    /// run is that one, which has not begun: the one at work has a word of its own, but for a run
    /// that only waits for its own work.
    #[must_use]
    pub fn runs(&self, run: &str) -> bool {
        match self.active_run.as_deref() {
            Some(active) => active == run,
            None => {
                self.latest_run.as_deref() == Some(run)
                    && matches!(
                        self.status.as_str(),
                        "preparing" | "starting" | "running" | "waiting"
                    )
            }
        }
    }

    fn run_status(&self) -> Option<&str> {
        self.latest_run
            .as_ref()
            .map(|_| match self.status.as_str() {
                "idle" => "completed",
                status => status,
            })
    }

    /// Whether the thread itself has asked for the user, or failed, since it was snoozed: what
    /// ends a snooze early, whatever its time says. A subagent or a side chat that asks ends it
    /// too, which the lists see to.
    pub(crate) fn raised_hand(&self) -> bool {
        raised_hand(self, None)
    }

    /// Since when a thread that was snoozed counts as back, where it raised its hand
    /// (`threadWokeAt`): at a new failure or question, else when it was last written.
    pub(crate) fn raised_at(&self) -> Option<Millis> {
        let failed = (self.runtime() == Some("failed")).then(|| {
            if self.latest_run.is_some() && self.status == "failed" {
                self.completed_at
            } else {
                self.updated_at
            }
        });
        let failed =
            (failed.flatten()).filter(|at| self.snoozed_at.is_none_or(|snoozed| *at > snoozed));
        let asked = self
            .asked_at
            .filter(|at| self.snoozed_at.is_some_and(|snoozed| *at > snoozed));
        failed.max(asked).or_else(|| match self.runtime() {
            Some(_) => self.updated_at,
            None => self.snoozed_at,
        })
    }

    /// Shown in thread lists, not inside a parent's view (`isListedThreadLineage`).
    fn listed(&self) -> bool {
        !self.subagent && !self.side_chat && !self.workflow_step && !self.report
    }

    /// What the thread's own open card asks, where an expired login is no question of the agent's.
    fn asks(&self) -> Option<Asks> {
        match self.request.as_ref()?.kind.as_str() {
            "auth_refresh" => None,
            "user_input" => Some(Asks::Input),
            _ => Some(Asks::Approval),
        }
    }

    fn child_live(&self) -> bool {
        match &self.activity_status {
            Some(activity) => activity.is_some(),
            None => matches!(
                self.status.as_str(),
                "preparing" | "starting" | "running" | "waiting"
            ),
        }
    }

    /// Its run goes on, and does not only wait for a thread (`delegatedChildIsWorking`).
    pub(crate) fn at_work(&self) -> bool {
        let runs = matches!(
            self.runtime(),
            Some("preparing" | "queued" | "starting" | "running" | "waiting")
        );
        runs && !self.blocked_on_wait
    }

    /// `shellRuntime`'s status: work in the background parks the run at idle.
    pub(crate) fn runtime(&self) -> Option<&str> {
        let parked = self.held && self.status != "failed";
        let activity = self.activity_status.as_ref().and_then(Option::as_deref);
        if parked {
            Some("idle")
        } else if self.latest_run.is_some() {
            activity.or(Some(&self.status))
        } else {
            activity
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Asks {
    Input,
    /// A question only the user may answer.
    UserOnly,
    Approval,
}

fn raise<'a>(flags: &mut HashMap<&'a str, Asks>, id: &'a str, asks: Asks) {
    let flag = flags.entry(id).or_insert(asks);
    *flag = (*flag).max(asks);
}

/// The listed threads as a screen reader is told of them (`startBackgroundThreadAnnouncements`,
/// `resolveBackgroundThreadRequest`, `resolveBackgroundThreadRunStatus`).
#[must_use]
pub fn spoken(rows: &[Arc<ThreadRow>], now: Millis) -> Vec<spoken::Thread> {
    let below = rolled_up(rows);
    let listed = rows.iter().filter(|row| row.facts.listed());
    listed
        .map(|row| {
            let facts = &row.facts;
            let below = below.get(row.id.as_str()).copied();
            let own = facts.asks();
            let own_id = || facts.request.as_ref().map(|one| one.id.clone());
            let (request, request_id) = match (own, below) {
                (Some(Asks::Approval), _) => (Some(spoken::Asked::Approval), own_id()),
                (_, Some(Asks::Approval)) => (Some(spoken::Asked::Approval), None),
                (Some(_), _) => (Some(spoken::Asked::Input), own_id()),
                (None, Some(_)) => (Some(spoken::Asked::Input), None),
                (None, None) => (None, None),
            };
            let quiet = facts.stop_requested
                || facts.quiet
                || facts.held
                || facts.background_wake && facts.monitor;
            spoken::Thread {
                id: row.id.clone(),
                title: row.title.clone(),
                request,
                request_id,
                run: facts.latest_run.clone(),
                run_status: facts
                    .run_status()
                    .filter(|status| !(quiet && *status == "completed"))
                    .map(str::to_owned),
                active_run: facts.active_run.clone(),
                snoozed: snoozed(facts, below, facts.completed_at, now),
            }
        })
        .collect()
}

/// What subagents and side chats ask, by the thread that shows it.
fn rolled_up(rows: &[Arc<ThreadRow>]) -> HashMap<&str, Asks> {
    let by_id: HashMap<&str, &Facts> = rows
        .iter()
        .map(|row| (row.id.as_str(), &row.facts))
        .collect();
    let mut flags: HashMap<&str, Asks> = HashMap::new();
    for row in rows {
        let child = &row.facts;
        let parent = child.parent.as_deref();
        if child.side_chat {
            let asks = child.asks().or(child.user_action.then_some(Asks::Input));
            if let (Some(parent), Some(asks)) = (parent, asks) {
                raise(&mut flags, parent, asks);
            }
            continue;
        }
        if !child.subagent || child.provider_native {
            continue;
        }
        let user_only = child.request.as_ref().is_some_and(|one| one.user_only);
        let open = (child.child_live() || user_only).then(|| child.asks());
        let asks = open.flatten().or(child.user_action.then_some(Asks::Input));
        let asks = match asks {
            Some(Asks::Input) if user_only || child.user_action => Asks::UserOnly,
            Some(asks) => asks,
            None => continue,
        };
        // An idle parent that is about to be woken for the question still answers it itself.
        let asked = child.request.as_ref().and_then(|one| one.created_at);
        let above = parent.and_then(|parent| by_id.get(parent));
        if let (Asks::Input, Some(above), Some(asked)) = (asks, above, asked) {
            let after = |at: Option<Millis>| at.is_some_and(|at| at >= asked);
            let stopped = matches!(above.status.as_str(), "interrupted" | "cancelled");
            if above.status == "queued"
                || !(after(above.requested_at) || stopped && after(above.completed_at))
            {
                continue;
            }
        }
        let mut seen = HashSet::from([row.id.as_str()]);
        let mut next = parent;
        while let Some(id) = next {
            if !seen.insert(id) {
                break;
            }
            let above = by_id.get(id);
            // A live coordinator can answer child questions.
            if asks == Asks::Input && above.is_none_or(|above| above.child_live()) {
                break;
            }
            raise(&mut flags, id, asks);
            next = above
                .filter(|above| above.subagent || above.side_chat)
                .and_then(|above| above.parent.as_deref());
        }
    }
    flags
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Approval,
    Input,
    /// The agent waits on work only the user can finish.
    Action,
    /// A guest is waiting on the owner.
    Request,
    Preparing,
    Working,
    Waiting,
    Failed,
    Limited,
    Ready,
}

impl Status {
    fn word(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Input => "input",
            Self::Action => "action",
            Self::Request => "request",
            Self::Preparing => "preparing",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Failed => "failed",
            Self::Limited => "limited",
            Self::Ready => "ready",
        }
    }

    fn needs_attention(self) -> bool {
        matches!(
            self,
            Self::Approval
                | Self::Input
                | Self::Action
                | Self::Request
                | Self::Failed
                | Self::Limited
        )
    }
}

/// What the coordinator looks at, of one thread at one moment (`ThreadNotificationObservation`).
#[derive(Clone, Debug, PartialEq)]
struct Observation {
    status: Status,
    /// The status and the request, or the status and the run, while the thread needs attention.
    attention: Option<String>,
    request_id: Option<String>,
    /// The thread is idle and its latest run completed.
    settled: bool,
    completed_at: Option<Millis>,
    background_wake: bool,
}

/// The web app's `resolveThreadListStatus`, apart from how the connection is (`glance.rs` adds
/// that).
pub(crate) fn list_status(facts: &Facts, below: Option<Asks>) -> Status {
    let own = facts.asks();
    let approval = own == Some(Asks::Approval);
    let question = own == Some(Asks::Input) || facts.user_action;
    let failure = || match facts.error_class.as_deref() {
        Some("usage_limit") => Status::Limited,
        _ => Status::Failed,
    };
    if approval || below == Some(Asks::Approval) {
        Status::Approval
    } else if question || below.is_some() {
        let card = own == Some(Asks::Input) || below == Some(Asks::Input);
        if !card && facts.user_action {
            Status::Action
        } else {
            Status::Input
        }
    } else if facts.guests > 0 {
        Status::Request
    } else {
        match facts.runtime() {
            Some("running") if facts.blocked_on_wait => Status::Waiting,
            Some("preparing") => Status::Preparing,
            Some("queued" | "starting" | "running" | "waiting") => Status::Working,
            Some("idle") => Status::Waiting,
            Some("failed") => failure(),
            _ => Status::Ready,
        }
    }
}

fn observe(facts: &Facts, below: Option<Asks>) -> Observation {
    let own = facts.asks();
    let approval = own == Some(Asks::Approval);
    let question = own == Some(Asks::Input) || facts.user_action;
    let status = list_status(facts, below);
    let run_status = facts.run_status();
    let status = if status == Status::Ready && run_status == Some("failed") {
        Status::Failed
    } else {
        status
    };
    let own_id = || facts.request.as_ref().map(|one| one.id.clone());
    let request_id = status.needs_attention().then_some(()).and_then(|()| {
        if approval {
            own_id()
        } else if below == Some(Asks::Approval) {
            None
        } else if question {
            own_id()
        } else {
            None
        }
    });
    let attention = status.needs_attention().then(|| match &request_id {
        Some(id) => format!("{}:{id}", status.word()),
        None => format!(
            "{}:{}",
            facts.latest_run.as_deref().unwrap_or_default(),
            status.word()
        ),
    });
    let completed = status == Status::Ready && run_status == Some("completed");
    let settled = completed && !(facts.background_wake && facts.monitor);
    Observation {
        status,
        attention,
        request_id,
        settled,
        completed_at: facts.completed_at.filter(|_| settled),
        background_wake: facts.background_wake,
    }
}

/// `isSnoozedForNotification`: a completion that landed during the snooze stays quiet even when
/// it is heard of after the thread woke.
fn snoozed(facts: &Facts, below: Option<Asks>, completed: Option<Millis>, now: Millis) -> bool {
    let at = |now: Millis| {
        let asleep = facts.snoozed_until.is_some_and(|until| until > now);
        asleep && !raised_hand(facts, below)
    };
    if at(now) {
        return true;
    }
    let Some(completed) = completed else {
        return false;
    };
    if facts.snoozed_at.is_some_and(|since| completed < since) {
        return false;
    }
    at(completed)
}

/// Only a request for the user or a fresh failure ends a snooze early.
fn raised_hand(facts: &Facts, below: Option<Asks>) -> bool {
    let kind = facts.request.as_ref().map(|one| one.kind.as_str());
    if kind.is_some_and(|kind| kind != "user_input") {
        return true;
    }
    if kind.is_some() || facts.user_action {
        let asked_before = matches!(
            (facts.asked_at, facts.snoozed_at),
            (Some(asked), Some(snoozed)) if asked <= snoozed
        );
        if !asked_before {
            return true;
        }
    }
    if below.is_some() || facts.guests > 0 {
        return true;
    }
    if facts.runtime() != Some("failed") {
        return false;
    }
    let failed_at = if facts.latest_run.is_some() && facts.status == "failed" {
        facts.completed_at
    } else {
        facts.updated_at
    };
    match (facts.snoozed_at, failed_at) {
        (None, _) => true,
        (Some(snoozed), Some(failed)) => failed > snoozed,
        (Some(_), None) => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Input,
    Completion,
}

/// Something worth telling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub thread: String,
    pub kind: Kind,
    pub status: Status,
    /// The thread's title.
    pub body: String,
    /// Until when the thread had been seen: a later visit, from anywhere, has read the alert.
    pub visited_at: Option<Millis>,
}

impl Alert {
    #[must_use]
    pub fn title(&self) -> &'static str {
        match (self.kind, self.status) {
            (Kind::Completion, _) => "Thread completed",
            (_, Status::Approval) => "Approval needed",
            (_, Status::Limited) => "Usage limit reached",
            (_, Status::Failed) => "Thread failed",
            (_, Status::Request) => "Guest request",
            _ => "Input needed",
        }
    }
}

struct Seen {
    row: Arc<ThreadRow>,
    below: Option<Asks>,
    observation: Observation,
}

struct Release {
    /// The completion it is for.
    at: Millis,
    /// None while the list is stale.
    due: Option<Millis>,
}

/// The threads as last seen, and what has been told about them
/// (`createThreadNotificationGate`).
#[derive(Default)]
pub struct Watch {
    seen: HashMap<String, Seen>,
    /// The newest completion already told, or deliberately skipped.
    handled: HashMap<String, Millis>,
    releases: HashMap<String, Release>,
    /// Requests seen since the thread last stopped needing attention.
    attended: HashMap<String, HashSet<String>>,
}

impl Watch {
    /// The list is not live: what waits out its grace waits for the list too.
    pub fn pause(&mut self) {
        for release in self.releases.values_mut() {
            release.due = None;
        }
    }

    /// Takes the list as it is now.
    pub fn list(&mut self, rows: &[Arc<ThreadRow>], now: Millis) -> Vec<Alert> {
        let flags = rolled_up(rows);
        let mut alerts = Vec::new();
        let mut listed = HashSet::new();
        for row in rows.iter().filter(|row| row.facts.listed()) {
            let id = row.id.as_str();
            listed.insert(id);
            let below = flags.get(id).copied();
            let prior = self.seen.get(id);
            let unchanged =
                prior.is_some_and(|seen| Arc::ptr_eq(&seen.row, row) && seen.below == below);
            let waits = self
                .releases
                .get(id)
                .is_some_and(|release| release.due.is_none());
            if unchanged && !waits {
                continue;
            }
            let prior = prior.map(|seen| seen.observation.clone());
            let observation = observe(&row.facts, below);
            let kind = self.observe(id, prior.as_ref(), &observation, &row.facts, below, now);
            if let Some(kind) = kind {
                alerts.push(alert(row, kind, observation.status));
            }
            let seen = Seen {
                row: Arc::clone(row),
                below,
                observation,
            };
            self.seen.insert(id.to_owned(), seen);
        }
        self.seen.retain(|id, _| listed.contains(id.as_str()));
        self.handled.retain(|id, _| listed.contains(id.as_str()));
        self.releases.retain(|id, _| listed.contains(id.as_str()));
        self.attended.retain(|id, _| listed.contains(id.as_str()));
        alerts
    }

    fn observe(
        &mut self,
        id: &str,
        prior: Option<&Observation>,
        next: &Observation,
        facts: &Facts,
        below: Option<Asks>,
        now: Millis,
    ) -> Option<Kind> {
        // Stopped and silent runs never tell of completion.
        let silenced =
            facts.stop_requested || facts.quiet || snoozed(facts, below, next.completed_at, now);
        // The grace survives updates that keep the wake's completion; anything else ends it.
        let pending = self.releases.remove(id);
        if let Some(mut release) = pending
            && Some(release.at) == next.completed_at
            && !silenced
        {
            release.due.get_or_insert(now + GRACE);
            self.releases.insert(id.to_owned(), release);
            return None;
        }
        if (prior.is_none() || silenced)
            && let Some(at) = next.completed_at
        {
            let handled = self.handled.entry(id.to_owned()).or_insert(at);
            *handled = (*handled).max(at);
        }
        let fresh = self.attend(id, prior, next);
        prior?;
        if fresh {
            return Some(Kind::Input);
        }
        let at = next.completed_at.filter(|_| next.settled)?;
        if self.handled.get(id).is_some_and(|handled| at <= *handled) {
            return None;
        }
        if next.background_wake {
            let release = Release {
                at,
                due: Some(now + GRACE),
            };
            self.releases.insert(id.to_owned(), release);
            return None;
        }
        self.handled.insert(id.to_owned(), at);
        Some(Kind::Completion)
    }

    /// Whether the thread needs attention for something new. A request with an id is told once.
    fn attend(&mut self, id: &str, prior: Option<&Observation>, next: &Observation) -> bool {
        let Some(attention) = &next.attention else {
            self.attended.remove(id);
            return false;
        };
        if next.request_id.is_none() {
            return prior.and_then(|prior| prior.attention.as_ref()) != Some(attention);
        }
        let seen = self.attended.entry(id.to_owned()).or_default();
        seen.insert(attention.clone())
    }

    /// The completions whose grace is over.
    pub fn due(&mut self, now: Millis) -> Vec<Alert> {
        let over: Vec<String> = self
            .releases
            .iter()
            .filter(|(_, release)| release.due.is_some_and(|due| due <= now))
            .map(|(id, _)| id.clone())
            .collect();
        let mut alerts = Vec::new();
        for id in over {
            let Some(release) = self.releases.remove(&id) else {
                continue;
            };
            self.handled.insert(id.clone(), release.at);
            if let Some(seen) = self.seen.get(&id) {
                alerts.push(alert(&seen.row, Kind::Completion, seen.observation.status));
            }
        }
        alerts
    }

    /// When [`Watch::due`] has something next.
    #[must_use]
    pub fn next_due(&self) -> Option<Millis> {
        self.releases
            .values()
            .filter_map(|release| release.due)
            .min()
    }

    /// Until when a thread has been seen, from anywhere.
    #[must_use]
    pub fn visited_at(&self, thread: &str) -> Option<Millis> {
        self.seen.get(thread)?.row.facts.visited_at
    }

    #[must_use]
    pub fn lists(&self, thread: &str) -> bool {
        self.seen.contains_key(thread)
    }
}

fn alert(row: &ThreadRow, kind: Kind, status: Status) -> Alert {
    Alert {
        thread: row.id.clone(),
        kind,
        status,
        body: row.title.clone(),
        visited_at: row.facts.visited_at,
    }
}

/// What the device does with alerts (`notificationMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Off,
    Notifications,
    Sound,
    WithSound,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Off, Self::Notifications, Self::Sound, Self::WithSound];

    /// Whether the app plays a sound of its own.
    #[must_use]
    pub fn sounds(self) -> bool {
        matches!(self, Self::Sound | Self::WithSound)
    }

    /// Whether the system is told.
    #[must_use]
    pub fn notifies(self) -> bool {
        matches!(self, Self::Notifications | Self::WithSound)
    }

    /// As the web app writes it.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Notifications => "notifications",
            Self::Sound => "sound",
            Self::WithSound => "notifications-and-sound",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Notifications => "Notifications only",
            Self::Sound => "Sound only",
            Self::WithSound => "Notifications with sound",
        }
    }
}

/// The settings of the web app's "Notifications" that this app has. Off until chosen, as there, but
/// for the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub mode: Mode,
    /// Finished turns stay quiet; approvals, questions and failures still tell.
    pub only_when_needed: bool,
    /// A message in the window when another thread finishes, fails or needs the user.
    pub in_app: bool,
    /// A message when a machine asks to join the person's account.
    pub join_requests: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            only_when_needed: false,
            in_app: false,
            join_requests: true,
        }
    }
}

impl Preferences {
    /// Whether an alert of this kind is heard.
    #[must_use]
    pub fn sounds(self, kind: Kind) -> bool {
        self.mode.sounds() && !self.quiet(kind)
    }

    /// Whether the system is told of an alert of this kind.
    #[must_use]
    pub fn posts(self, kind: Kind) -> bool {
        self.mode.notifies() && !self.quiet(kind)
    }

    fn quiet(self, kind: Kind) -> bool {
        self.only_when_needed && kind == Kind::Completion
    }
}

const FILE: &str = "notifications.json";

impl Store {
    #[must_use]
    pub fn alerts(&self) -> Preferences {
        let kept = std::fs::read_to_string(self.folder().join(FILE));
        let kept: Value = kept
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mode = Mode::ALL
            .into_iter()
            .find(|mode| kept["notificationMode"] == mode.word());
        Preferences {
            mode: mode.unwrap_or_default(),
            only_when_needed: kept["notificationsOnlyWhenNeeded"] == true,
            in_app: kept["inAppNotificationsEnabled"] == true,
            join_requests: kept["hostRequestNotificationsEnabled"] != false,
        }
    }

    /// Keeps what `chosen` changes of `before`, as the file has the rest now, and gives back
    /// both together.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn change_alerts(
        &self,
        before: Preferences,
        chosen: Preferences,
    ) -> std::io::Result<Preferences> {
        let _lock = self.hold_choices()?;
        let mut kept = self.alerts();
        if chosen.mode != before.mode {
            kept.mode = chosen.mode;
        }
        if chosen.only_when_needed != before.only_when_needed {
            kept.only_when_needed = chosen.only_when_needed;
        }
        if chosen.in_app != before.in_app {
            kept.in_app = chosen.in_app;
        }
        if chosen.join_requests != before.join_requests {
            kept.join_requests = chosen.join_requests;
        }
        let value = json!({
            "notificationMode": kept.mode.word(),
            "notificationsOnlyWhenNeeded": kept.only_when_needed,
            "inAppNotificationsEnabled": kept.in_app,
            "hostRequestNotificationsEnabled": kept.join_requests,
        });
        self.put_file(FILE, talia_json::stringify(&value).as_bytes())?;
        Ok(kept)
    }
}

#[cfg(test)]
mod tests;
