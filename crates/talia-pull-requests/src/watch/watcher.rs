//! What reads watched pull requests and tells their threads the news
//! (`PullRequestWatchReactor.ts`). Upstream also polls the checks of hosts
//! without a change feed, and follows GitHub's feed where the account has one;
//! here the two-minute sweep is all.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt;
use regex::Regex;
use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2Notification,
    OrchestrationV2NotificationSourceMonitorPullRequestSection as Section,
    OrchestrationV2ThreadHandoff as Handoff, OrchestrationV2TurnItemStatus as ItemStatus,
    PullRequestState, ThreadPullRequestLinkSource as Source, ThreadPullRequestWatch as Watch,
};
use talia_fold::{PullRequestKey, pull_request_key, pull_request_links};
use talia_kernel::{DispatchOptions, Dispatcher, Env};
use talia_model::{
    Command, CommandId, InternalCommand, MessageId, PullRequestLink, Thread, ThreadId, TurnItem,
    WatchReading, WatchWake,
};
use talia_prims::DateTimeUtc;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::message;
use super::rules::{Check, Detail, MISSING_TOLD, NO_CHECKS_MS, Remark, evaluate};
use crate::summary::{ReadFailure, Reason};

/// Full sweeps spend the account's shared host quota on reviews as well as CI.
pub(crate) const SWEEP_MS: u64 = 2 * 60_000;
/// How often running checks are read between sweeps.
pub(crate) const CHECKS_MS: u64 = 30_000;
/// A push can target another branch, so an unchanged head cannot hold the
/// thread forever.
const PUSH_GRACE_MS: i64 = 30_000;
const READ_FAILURE_LIMIT: u32 = 8;
const CURSOR_FAILURE_LIMIT: u32 = 3;
/// Group reads in flight at once, inside the host's own request limit.
const GROUP_READS: usize = 4;
/// Without fingerprints, how long a quiet pull request stands unread.
const QUIET_REREAD_MS: i64 = 10 * 60_000;
/// Reread despite unchanged fingerprints; they miss review-thread comment edits.
const FINGERPRINT_REREAD_MS: i64 = 30 * 60_000;

/// What a cheap read says changed: the state of the head, and the comments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    pub status: String,
    pub remarks: String,
    /// `status` changes with anything a detail read would, so one that did
    /// not spares that read while checks run.
    pub covers_detail: bool,
}

/// The host as the watch reads it. `reference` is a `PullRequestRef`.
#[async_trait]
pub trait WatchHost: Send + Sync {
    /// `pullRequests.detail`, never an earlier answer.
    async fn detail(&self, reference: &Value) -> Result<Value, ReadFailure>;
    /// The conversation: from its start, or from the `nextRemarks` of an
    /// earlier answer.
    async fn activity(
        &self,
        reference: &Value,
        after: Option<&Value>,
    ) -> Result<Value, ReadFailure>;
    async fn thread_comments(&self, input: &Value) -> Result<Value, ReadFailure>;
    async fn fingerprint(&self, reference: &Value) -> Result<Option<Fingerprint>, ReadFailure>;
    /// `pullRequests.checks` of a host that sends no change events: its
    /// `state` and `checks`.
    async fn checks(&self, reference: &Value) -> Result<Value, ReadFailure>;
    /// Forgets what was read of the pull request.
    async fn invalidate(&self, reference: &Value);
    /// The host has news of the pull request: open views read it again.
    async fn moved(&self, reference: &Value);
    /// Follows the pull request's changes, where the host tells of them,
    /// until `stop` or until it tells no more.
    async fn changes(&self, reference: &Value, changed: mpsc::Sender<()>, stop: CancellationToken);
}

/// The change feeds being followed, by pull request.
#[derive(Default)]
pub struct Feeds(HashMap<String, (CancellationToken, JoinHandle<()>)>);

/// The stored threads that may hold a watch: not deleted, not archived.
#[async_trait]
pub trait WatchedThreads: Send + Sync {
    async fn watched(&self, only: Option<&ThreadId>) -> Vec<Thread>;
}

#[derive(Clone)]
struct Target {
    thread: Arc<Thread>,
    link: PullRequestLink,
    watch: Watch,
}

impl Target {
    fn key(&self) -> PullRequestKey {
        let link = &self.link;
        pull_request_key(&link.host, &link.repository, link.number, Some(&link.url))
    }

    /// Names this watch among those a group was last read for.
    fn watch_key(&self) -> String {
        format!("{} {}", self.thread.id, self.watch.started_at)
    }
}

struct Group {
    key: String,
    targets: Vec<Target>,
    fingerprint: String,
}

impl Group {
    fn reference(&self) -> Value {
        let first = &self.targets[0];
        let key = first.key();
        json!({
            "projectId": first.thread.project_id,
            "host": key.host,
            "repository": first.link.repository,
            "number": key.number,
        })
    }
}

/// The read of a conversation too long for one pass, carried on by the next
/// ones.
struct Pending {
    failures: u32,
    /// What was written by then is in no page that was read before an edit to
    /// it.
    started_at: i64,
    fingerprint: String,
    next: Value,
    seen: HashSet<String>,
    comments: HashMap<String, Value>,
    review_threads: Value,
}

/// The ends of the long review threads, read once while nothing moves.
struct Tails {
    fetched_at: i64,
    visible_through: i64,
    /// By thread: how many comments it had, and those past its first page.
    tails: HashMap<String, (u64, Vec<Remark>)>,
}

struct LastRead {
    pending: Option<Pending>,
    /// Remarks newer than a finished scan's start, which the next one takes.
    deferred_through: Option<i64>,
    at: i64,
    fingerprint: String,
    in_flight: bool,
    remarks_complete: bool,
    watches: HashSet<String>,
    status: Option<String>,
    remarks: Option<String>,
    /// The checks seen running, on a host that is asked for them between
    /// sweeps.
    pending_checks: Option<String>,
}

/// A wake held back so each thread gets one for everything a pass found.
struct Held {
    group: String,
    target: Target,
    next: Option<Watch>,
    ended: Option<Watch>,
    wake: Section,
    includes_remarks: bool,
}

#[derive(Default)]
struct Memory {
    read_failures: HashMap<String, u32>,
    last: HashMap<String, LastRead>,
    tails: HashMap<String, Tails>,
    held: Vec<Held>,
    /// The pull requests the last sweep read, and how each is named.
    watched: Vec<(String, Value)>,
}

/// The pull requests a merge or close command names, or all when one names
/// none.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Named {
    Any,
    Numbers(HashSet<u64>),
}

pub struct Watcher {
    host: Arc<dyn WatchHost>,
    threads: Arc<dyn WatchedThreads>,
    dispatcher: Arc<dyn Dispatcher>,
    env: Env,
    /// A pass reads watches and records new ones, so passes must not overlap.
    memory: tokio::sync::Mutex<Memory>,
    /// Each thread's merge and close commands, by item. One counts while it
    /// runs and, if it succeeded, until the read at its end is done.
    agent_ends: Mutex<HashMap<ThreadId, Ends>>,
}

/// Items of one thread, and whether each has ended.
type Ends = HashMap<String, (Named, bool)>;

fn set<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

fn millis(text: &str) -> Option<i64> {
    DateTimeUtc::parse(text).map(DateTimeUtc::millis)
}

/// The watches a thread has on linked pull requests.
fn targets(thread: Thread) -> Vec<Target> {
    let thread = Arc::new(thread);
    pull_request_links(&thread)
        .into_iter()
        .filter(|link| link.source != Source::StackDismissed)
        .filter_map(|link| {
            let watch = set(&link.watch)?.clone();
            let thread = Arc::clone(&thread);
            Some(Target {
                thread,
                link,
                watch,
            })
        })
        .collect()
}

/// Which watches a pass reads.
#[derive(Clone, Copy)]
enum Trigger<'a> {
    Sweep,
    /// Those whose checks were last seen running.
    Checks,
    /// Those of one pull request, or one project's of it, which something says
    /// changed.
    Of(&'a str),
}

fn pull_request_of(target: &Target) -> String {
    let key = target.key();
    format!("{}/{}#{}", key.host, key.repository, key.number)
}

/// The checks as far as a change of them is news.
fn checks_fingerprint(checks: &[Check]) -> String {
    let mut seen: Vec<_> = checks
        .iter()
        .map(|c| (&c.name, &c.status, c.required == Some(true)))
        .collect();
    seen.sort();
    format!("{seen:?}")
}

fn group_key(target: &Target) -> String {
    // By project because checkout access differs; one failure must not end
    // another project's watches.
    let key = target.key();
    format!(
        "{} {}/{}#{}",
        target.thread.project_id, key.host, key.repository, key.number
    )
}

fn snapshot_fingerprint(target: &Target) -> String {
    let Some(snapshot) = &target.link.snapshot else {
        return String::new();
    };
    let snapshot = serde_json::to_value(snapshot).unwrap_or_default();
    [
        "state",
        "updatedAt",
        "checksState",
        "mergeability",
        "rebaseRequired",
        "reviewDecision",
        "isDraft",
    ]
    .map(|field| snapshot[field].to_string())
    .join(" ")
}

/// A scan of a long conversation outlasts a failure or two, and a rate limit
/// does not count.
fn scan_failed(pending: &mut Option<Pending>, failure: &ReadFailure) {
    if matches!(failure.reason, Reason::RateLimited(_)) {
        return;
    }
    if let Some(scan) = pending {
        scan.failures += 1;
        if scan.failures >= CURSOR_FAILURE_LIMIT {
            *pending = None;
        }
    }
}

/// Whether the detail and the comments are to be read now.
fn plan(
    group: &Group,
    last: Option<&LastRead>,
    fingerprint: Option<&Fingerprint>,
    now: i64,
) -> (bool, bool) {
    let Some(last) = last else {
        return (true, true);
    };
    if group
        .targets
        .iter()
        .any(|t| !last.watches.contains(&t.watch_key()))
    {
        return (true, true);
    }
    // Nothing on the host changes when the no-checks deadline passes, or when a
    // push to another branch clears a watch's answer, so either alone prompts a
    // read.
    let checks_due = group.targets.iter().any(|t| {
        t.watch.checks_pending.is_none()
            || set(&t.watch.checks_awaited_since)
                .filter(|since| *since != MISSING_TOLD)
                .and_then(|since| millis(since))
                .is_some_and(|since| now - since >= NO_CHECKS_MS)
    });
    let Some(fingerprint) = fingerprint else {
        let read = last.in_flight
            || !last.remarks_complete
            || last.fingerprint != group.fingerprint
            || now - last.at >= QUIET_REREAD_MS;
        return (read || checks_due, read);
    };
    let activity = last.remarks.as_ref() != Some(&fingerprint.remarks)
        || !last.remarks_complete
        || now - last.at >= FINGERPRINT_REREAD_MS;
    let detail = activity
        || checks_due
        || last.status.as_ref() != Some(&fingerprint.status)
        || (last.in_flight && !fingerprint.covers_detail);
    (detail, activity)
}

fn watches_equal(left: &Watch, right: &Watch) -> bool {
    let list = |field: &Option<Option<Vec<_>>>| set(field).cloned().unwrap_or_default();
    left.started_at == right.started_at
        && left.head_sha == right.head_sha
        && left.failed_checks == right.failed_checks
        && left.passed == right.passed
        && left.passed_checks == right.passed_checks
        && list(&left.owed_checks) == list(&right.owed_checks)
        && list(&left.awaiting_approval) == list(&right.awaiting_approval)
        && left.approval_announced.flatten().unwrap_or(false)
            == right.approval_announced.flatten().unwrap_or(false)
        && left.remarks_through == right.remarks_through
        && left.remark_ids == right.remark_ids
        && left.conflicting == right.conflicting
        && left.rebase_required == right.rebase_required
        && left.merge_queue_removal_id == right.merge_queue_removal_id
        && left.wakes == right.wakes
        && left.awaiting_baseline == right.awaiting_baseline
        && left.checks_awaited_since == right.checks_awaited_since
        && left.checks_pending == right.checks_pending
        && left.until == right.until
}

fn reading(
    target: &Target,
    next: Option<Watch>,
    ended: Option<Watch>,
    remarks: bool,
) -> Option<WatchReading> {
    let key = target.key();
    Some(WatchReading {
        host: talia_contracts::TrimmedNonEmptyString::new(key.host).ok()?,
        repository: talia_contracts::TrimmedNonEmptyString::new(key.repository).ok()?,
        number: key.number,
        started_at: target.watch.started_at.clone(),
        watch: next,
        // A push can supersede a read even when the previous one already
        // cleared the checks.
        checks_pending_before: target.watch.checks_pending.flatten(),
        pushed_at_before: set(&target.watch.pushed_at).cloned(),
        ended_watch: ended,
        includes_remarks: remarks,
    })
}

fn notification(wake: &Section) -> Option<OrchestrationV2Notification> {
    serde_json::from_value(json!({
        "source": { "kind": "monitor" },
        "outcome": wake.outcome,
        "summary": wake.summary,
    }))
    .ok()
}

/// The words a shell command closes or merges.
fn named_by_command(command: &str) -> Option<Named> {
    if !talia_settlement::closes_a_pull_request(command) {
        return None;
    }
    static NAMED: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r#"\b(?:merge|close)\s+(?:-\S+\s+)*["']?(?:#?(\d+)|\S*/pulls?/(\d+))"#).ok()
    });
    let numbers: HashSet<u64> = NAMED
        .as_ref()
        .into_iter()
        .flat_map(|named| named.captures_iter(command))
        .filter_map(|found| found.get(1).or_else(|| found.get(2))?.as_str().parse().ok())
        .collect();
    Some(match numbers.is_empty() {
        true => Named::Any,
        false => Named::Numbers(numbers),
    })
}

/// The pull requests a `pull_request_merge` call merges, but for an `auto` one,
/// which the host makes later.
fn named_by_tool(tool: &str, input: &Value) -> Option<Named> {
    let tool = tool.rsplit("__").next().unwrap_or(tool);
    if tool.rsplit('.').next() != Some("pull_request_merge") {
        return None;
    }
    let fields = match input.get("args") {
        Some(args) if args.is_object() => args,
        _ => input,
    };
    if fields["auto"] == true {
        return None;
    }
    // A stack merge also merges the layers below the one it names.
    Some(match fields["number"].as_u64() {
        Some(number) if fields["stack"] != true => Named::Numbers(HashSet::from([number])),
        _ => Named::Any,
    })
}

impl Watcher {
    pub fn new(
        host: Arc<dyn WatchHost>,
        threads: Arc<dyn WatchedThreads>,
        dispatcher: Arc<dyn Dispatcher>,
        env: Env,
    ) -> Self {
        Self {
            host,
            threads,
            dispatcher,
            env,
            memory: tokio::sync::Mutex::default(),
            agent_ends: Mutex::default(),
        }
    }

    /// Reads every watch once.
    pub async fn sweep(&self) {
        self.pass(Trigger::Sweep).await;
    }

    /// Reads the checks last seen running, where the host sends no change
    /// events and can be asked for them alone.
    pub async fn checks(&self) {
        self.pass(Trigger::Checks).await;
    }

    /// Reads the watches of one pull request, which the host says changed.
    pub async fn read_changed(&self, pull_request: &str) {
        self.pass(Trigger::Of(pull_request)).await;
    }

    /// Follows the changes of each pull request the last sweep read, one
    /// feed each, and reads on each change. A feed that ended is asked for
    /// again, so a host that refused one is asked again each sweep.
    pub async fn follow(self: &Arc<Self>, feeds: &mut Feeds, stop: &CancellationToken) {
        let watched = self.memory.lock().await.watched.clone();
        feeds.0.retain(|pull_request, (end, _)| {
            let wanted = watched.iter().any(|(name, _)| name == pull_request);
            if !wanted {
                end.cancel();
            }
            wanted
        });
        for (pull_request, reference) in watched {
            let following = feeds.0.get(&pull_request);
            if following.is_some_and(|(_, feed)| !feed.is_finished()) {
                continue;
            }
            // Changes that land during a read make one more.
            let (changed, mut changes) = mpsc::channel(1);
            let (watcher, name) = (Arc::clone(self), pull_request.clone());
            tokio::spawn(async move {
                while changes.recv().await.is_some() {
                    watcher.read_changed(&name).await;
                }
            });
            let (host, end) = (Arc::clone(&self.host), stop.child_token());
            let feed = tokio::spawn({
                let end = end.clone();
                async move { host.changes(&reference, changed, end).await }
            });
            feeds.0.insert(pull_request, (end, feed));
        }
    }

    /// Reads the watches of a thread that have not been read yet, or whose
    /// answer a push or rerun cleared, so that a first read does not wait for a
    /// sweep.
    pub async fn read_new(&self, thread: &Thread) {
        let unread: Vec<(String, String, bool)> = targets(thread.clone())
            .iter()
            .map(|t| {
                (
                    group_key(t),
                    t.watch_key(),
                    t.watch.checks_pending.is_none(),
                )
            })
            .collect();
        let keys: Vec<String> = {
            let memory = self.memory.lock().await;
            unread
                .into_iter()
                .filter(|(group, watch, cleared)| {
                    *cleared
                        || !memory
                            .last
                            .get(group)
                            .is_some_and(|last| last.watches.contains(watch))
                })
                .map(|(group, ..)| group)
                .collect()
        };
        for key in keys {
            self.pass(Trigger::Of(&key)).await;
        }
    }

    /// A turn item: the agent needs no wake for a merge or close it made
    /// itself, and the thread's watches are read as such a command ends.
    pub async fn item(&self, item: &TurnItem) {
        let (id, thread, status, named, succeeded) = match item {
            TurnItem::CommandExecution(item) => {
                let failed = item.output_indicates_failure.flatten() == Some(true)
                    || item.exit_code.flatten().is_some_and(|code| code != 0);
                let named = named_by_command(&item.input);
                (&item.id, &item.thread_id, item.status, named, !failed)
            }
            TurnItem::DynamicTool(item) => {
                let tool = item.tool_name.as_ref().map(|name| name.as_str());
                let named = tool.and_then(|tool| named_by_tool(tool, &item.input));
                let failed = set(&item.output).is_some_and(|out| out["isError"] == true);
                (&item.id, &item.thread_id, item.status, named, !failed)
            }
            _ => return,
        };
        let id = id.to_string();
        let forget = |ends: &mut HashMap<ThreadId, Ends>| {
            if let Some(commands) = ends.get_mut(thread) {
                commands.remove(&id);
                if commands.is_empty() {
                    ends.remove(thread);
                }
            }
        };
        let active = matches!(
            status,
            ItemStatus::Idle | ItemStatus::Pending | ItemStatus::Running | ItemStatus::Waiting
        );
        {
            let mut ends = self.ends();
            let Some(named) = named else {
                // An update can reveal `auto` after an earlier one counted it.
                forget(&mut ends);
                return;
            };
            ends.entry(thread.clone())
                .or_default()
                .insert(id.clone(), (named, !active));
            if active {
                return;
            }
        }
        // Reading the watches as the command ends lets them end at once.
        if status == ItemStatus::Completed && succeeded {
            let watched = self.threads.watched(Some(thread)).await;
            for target in watched.into_iter().flat_map(targets) {
                let key = group_key(&target);
                self.memory.lock().await.last.remove(&key);
                self.pass(Trigger::Of(&key)).await;
            }
        }
        forget(&mut self.ends());
    }

    /// A run that stopped before its command reported that it ended.
    pub fn run_ended(&self, thread: &ThreadId) {
        let mut ends = self.ends();
        if let Some(commands) = ends.get_mut(thread) {
            commands.retain(|_, (_, ended)| *ended);
            if commands.is_empty() {
                ends.remove(thread);
            }
        }
    }

    fn ends(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, Ends>> {
        self.agent_ends
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn ended_by_agent(&self, target: &Target) -> bool {
        self.ends().get(&target.thread.id).is_some_and(|commands| {
            commands.values().any(|(named, _)| match named {
                Named::Any => true,
                Named::Numbers(numbers) => numbers.contains(&target.link.number),
            })
        })
    }

    async fn pass(&self, trigger: Trigger<'_>) {
        let mut memory = self.memory.lock().await;
        memory.held.clear();
        let checks = matches!(trigger, Trigger::Checks);
        if checks && memory.last.values().all(|l| l.pending_checks.is_none()) {
            return;
        }
        let watched = self.threads.watched(None).await;
        let mut groups: Vec<Group> = Vec::new();
        let mut ending = Vec::new();
        for target in watched.into_iter().flat_map(targets) {
            let key = group_key(&target);
            match trigger {
                Trigger::Of(only) if only != key && only != pull_request_of(&target) => continue,
                Trigger::Checks
                    if !memory.last.get(&key).is_some_and(|last| {
                        last.pending_checks.is_some() && last.watches.contains(&target.watch_key())
                    }) =>
                {
                    continue;
                }
                _ => {}
            }
            let thread = &target.thread;
            let departed = matches!(set(&thread.handoff), Some(Handoff::Variant2(_)));
            let settled = thread
                .settled_override
                .as_ref()
                .is_some_and(|o| serde_json::to_value(o).is_ok_and(|value| value == "settled"))
                || thread.settled_at.is_some();
            let subagent = thread.lineage.relationship_to_parent == Some(Relationship::Subagent);
            if departed || settled || subagent {
                ending.push(target);
                continue;
            }
            // The watch must survive a failed move, but it cannot wake the
            // thread while it moves.
            if matches!(set(&thread.handoff), Some(Handoff::Variant1(_))) {
                continue;
            }
            match groups.iter_mut().find(|group| group.key == key) {
                Some(group) => group.targets.push(target),
                None => groups.push(Group {
                    key,
                    targets: vec![target],
                    fingerprint: String::new(),
                }),
            }
        }
        for group in &mut groups {
            let mut prints: Vec<String> = group.targets.iter().map(snapshot_fingerprint).collect();
            prints.sort();
            prints.dedup();
            group.fingerprint = prints.join("\n");
        }
        if matches!(trigger, Trigger::Sweep) {
            let named = groups.iter().filter_map(|group| {
                Some((pull_request_of(group.targets.first()?), group.reference()))
            });
            let mut named: Vec<(String, Value)> = named.collect();
            named.sort_by(|a, b| a.0.cmp(&b.0));
            named.dedup_by(|a, b| a.0 == b.0);
            memory.watched = named;
            let present: HashSet<&String> = groups.iter().map(|g| &g.key).collect();
            memory.read_failures.retain(|key, _| present.contains(key));
            memory.last.retain(|key, _| present.contains(key));
            memory.tails.retain(|key, _| present.contains(key));
        }
        for target in ending {
            self.record(&target, None, None).await;
        }
        if checks {
            for group in groups {
                self.poll_checks(&mut memory, group).await;
            }
            return self.send_held(&mut memory).await;
        }
        let changed = matches!(trigger, Trigger::Of(_));
        // Every fingerprint is asked for at once so the host can batch them.
        let asked: Vec<_> = groups
            .iter()
            .map(|group| self.fingerprint(group.reference(), changed))
            .collect();
        let prints: Vec<_> = futures_util::stream::iter(asked)
            .buffered(GROUP_READS * 4)
            .collect()
            .await;
        for (group, print) in groups.into_iter().zip(prints) {
            match print {
                // A rate limit pauses the reads; a merged snapshot still ends.
                Err(error) if matches!(error.reason, Reason::RateLimited(_)) => {
                    self.end_merged(&mut memory, group).await;
                }
                print => {
                    let print = print.ok().flatten();
                    // Open views read again only when the host's state moved.
                    let last = memory.last.get(&group.key);
                    let news = print.as_ref().is_some_and(|print| {
                        !last.is_some_and(|last| {
                            last.status.as_ref() == Some(&print.status)
                                && last.remarks.as_ref() == Some(&print.remarks)
                        })
                    });
                    if changed && news {
                        self.host.moved(&group.reference()).await;
                    }
                    self.read_group(&mut memory, group, print).await;
                }
            }
        }
        self.send_held(&mut memory).await;
    }

    /// Upstream's `pollChecks`: reads the pull request when its checks are no
    /// longer as last seen.
    async fn poll_checks(&self, memory: &mut Memory, group: Group) {
        let seen = memory.last.get(&group.key);
        let Some(seen) = seen.and_then(|last| last.pending_checks.clone()) else {
            return;
        };
        let pending = |t: &Target| set(&t.watch.checks_pending) == Some(&true);
        if !group.targets.iter().any(pending) {
            return;
        }
        // GitLab's fingerprint sees a pipeline move before its checks' answer
        // grows old.
        let status = memory
            .last
            .get(&group.key)
            .and_then(|last| last.status.clone());
        if let Some(status) = status {
            match self.fingerprint(group.reference(), false).await {
                Err(error) if matches!(error.reason, Reason::RateLimited(_)) => return,
                Ok(Some(print)) if print.status == status => return,
                Ok(Some(print)) => return self.read_group(memory, group, Some(print)).await,
                Ok(None) | Err(_) => {}
            }
        }
        let reference = group.reference();
        // A failed read is the next sweep's to tell of.
        let Ok(found) = self.host.checks(&reference).await else {
            return;
        };
        let checks: Vec<Check> =
            serde_json::from_value(found["checks"].clone()).unwrap_or_default();
        if found["state"] == "open" && checks_fingerprint(&checks) == seen {
            return;
        }
        // Checks carry no head commit: a read of the whole confirms the news.
        self.host.invalidate(&reference).await;
        self.read_group(memory, group, None).await;
    }

    async fn fingerprint(
        &self,
        reference: Value,
        changed: bool,
    ) -> Result<Option<Fingerprint>, ReadFailure> {
        // What the server says changed may be newer than a held answer.
        if changed {
            self.host.invalidate(&reference).await;
        }
        self.host.fingerprint(&reference).await
    }

    /// Records what was read, unless the watch moved on meanwhile: the
    /// orchestrator applies it only while the same watch is on.
    async fn record(&self, target: &Target, next: Option<Watch>, ended: Option<Watch>) -> bool {
        let Some(read) = reading(target, next, ended, false) else {
            return false;
        };
        self.send(target, read, Vec::new(), None).await
    }

    async fn send(
        &self,
        target: &Target,
        reading: WatchReading,
        others: Vec<WatchReading>,
        wake: Option<(Section, Vec<Section>)>,
    ) -> bool {
        let uuid = self.env.uuids.v4();
        let thread_id = target.thread.id.clone();
        let wake = match wake {
            None => None,
            Some((wake, sections)) => {
                let Some(notification) = notification(&wake) else {
                    return false;
                };
                let Ok(message_id) = MessageId::new(format!("message:pr-watch:{uuid}")) else {
                    return false;
                };
                Some(Box::new(WatchWake {
                    message_id,
                    text: wake.text,
                    notification,
                    sections,
                }))
            }
        };
        let Ok(command_id) = CommandId::new(format!("server:pr-watch:{thread_id}:{uuid}")) else {
            return false;
        };
        let command = InternalCommand::ThreadPullRequestWatchSync {
            command_id,
            thread_id: thread_id.clone(),
            reading: Box::new(reading),
            others,
            wake,
        };
        let sent = self
            .dispatcher
            .dispatch(Command::from(command), DispatchOptions::default())
            .await;
        match sent {
            Ok(_) => true,
            Err(error) => {
                let error = &error as &dyn std::error::Error;
                tracing::warn!(thread = %thread_id, error, "pull request watch update failed");
                false
            }
        }
    }

    async fn send_one(&self, memory: &mut Memory, item: Held) {
        let Some(read) = reading(&item.target, item.next, item.ended, item.includes_remarks) else {
            return;
        };
        let wake = Some((item.wake, Vec::new()));
        if !self.send(&item.target, read, Vec::new(), wake).await {
            memory.last.remove(&item.group);
        }
    }

    /// One wake a thread for everything the pass found.
    async fn send_held(&self, memory: &mut Memory) {
        let mut threads: Vec<(ThreadId, Vec<Held>)> = Vec::new();
        for item in std::mem::take(&mut memory.held) {
            let id = item.target.thread.id.clone();
            match threads.iter_mut().find(|(held, _)| *held == id) {
                Some((_, items)) => items.push(item),
                None => threads.push((id, vec![item])),
            }
        }
        for (_, mut items) in threads {
            if items.len() > 1 && self.send_together(&items).await {
                continue;
            }
            // A watch that ended or moved during the pass fails the whole
            // command; each then goes on its own.
            for item in items.drain(..) {
                self.send_one(memory, item).await;
            }
        }
    }

    async fn send_together(&self, items: &[Held]) -> bool {
        let readings: Option<Vec<WatchReading>> = items
            .iter()
            .map(|item| {
                reading(
                    &item.target,
                    item.next.clone(),
                    item.ended.clone(),
                    item.includes_remarks,
                )
            })
            .collect();
        let sections: Vec<&Section> = items.iter().map(|item| &item.wake).collect();
        let Some((text, outcome, summary)) =
            talia_rules::combine_pull_request_watch_wakes(&sections)
        else {
            return false;
        };
        let Some(mut readings) = readings else {
            return false;
        };
        let first = readings.remove(0);
        let combined = Section {
            text,
            outcome,
            summary,
        };
        let sections = items.iter().map(|item| item.wake.clone()).collect();
        self.send(
            &items[0].target,
            first,
            readings,
            Some((combined, sections)),
        )
        .await
    }

    async fn finished(&self, memory: &mut Memory, group: &str, target: Target, detail: &Detail) {
        if self.ended_by_agent(&target) {
            self.record(&target, None, None).await;
            return;
        }
        if let Some(wake) = message::end(target.link.number, &target.link.url, detail) {
            memory.held.push(Held {
                group: group.to_owned(),
                target,
                next: None,
                ended: None,
                wake,
                includes_remarks: false,
            });
        }
    }

    /// A merged pull request's watch holds its thread from settling, so it must
    /// not wait out the host. Answers with the targets still to be read.
    async fn end_merged(&self, memory: &mut Memory, mut group: Group) -> Group {
        let (merged, open): (Vec<Target>, Vec<Target>) = group.targets.into_iter().partition(|t| {
            t.link
                .snapshot
                .as_ref()
                .is_some_and(|s| s.state == PullRequestState::Merged)
        });
        for target in merged {
            let snapshot = serde_json::to_value(&target.link.snapshot).unwrap_or_default();
            if let Ok(detail) = serde_json::from_value::<Detail>(snapshot) {
                self.finished(memory, &group.key, target, &detail).await;
            }
        }
        group.targets = open;
        group
    }

    async fn give_up(&self, target: &Target, failure: &ReadFailure) {
        let (number, url) = (target.link.number, &target.link.url);
        // The message is the host's own setup instruction, never a
        // subprocess's output.
        let unusable = matches!(
            failure.reason,
            Reason::MissingTool | Reason::Unauthenticated
        )
        .then(|| failure.wire()["requirement"].as_str().map(str::to_owned))
        .flatten();
        let text = match &unusable {
            None => format!(
                "talia stopped watching pull request #{number} ({url}) because it failed to read it from the host {READ_FAILURE_LIMIT} times in a row. Check it yourself, and call watch_pull_request only if it is still open."
            ),
            Some(why) => format!(
                "talia stopped watching pull request #{number} ({url}) because the talia server cannot use the host: {why} Fix that on the server, then call watch_pull_request only if it is still open."
            ),
        };
        let why = match unusable {
            None => "could not read it",
            Some(_) => "host not set up on the server",
        };
        let wake = message::section(
            text,
            talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome::Failed,
            format!("#{number}: stopped watching, {why}"),
        );
        let sent = match (wake, reading(target, None, None, false)) {
            (Some(wake), Some(read)) => {
                self.send(target, read, Vec::new(), Some((wake, Vec::new())))
                    .await
            }
            _ => false,
        };
        if !sent {
            self.record(target, None, None).await;
        }
    }

    /// The remarks of a page with the long review threads read to their ends,
    /// `None` when the host does not give them all, an error when it could not
    /// be asked.
    async fn remarks(
        &self,
        tails: &mut HashMap<String, Tails>,
        group: &str,
        reference: &Value,
        page: (&[Value], &Value),
        reread_ms: i64,
    ) -> Result<Option<Vec<Remark>>, ReadFailure> {
        let now = self.env.clock.now_millis();
        let (comments, review_threads) = page;
        let Ok(mut remarks) =
            serde_json::from_value::<Vec<Remark>>(Value::Array(comments.to_vec()))
        else {
            return Ok(None);
        };
        let visible_through = remarks
            .iter()
            .filter_map(|remark| millis(remark.active_at()))
            .fold(0, i64::max);
        let count = |thread: &Value| thread["commentCount"].as_u64().unwrap_or_default();
        let paginated: Vec<&Value> = review_threads
            .as_array()
            .into_iter()
            .flatten()
            .filter(|thread| thread["nextCommentsCursor"].is_string())
            .collect();
        // All the tails share one watermark, so a newer remark or a changed
        // thread reads them all again before it can advance.
        let cached = tails.remove(group).filter(|cached| {
            now - cached.fetched_at < reread_ms
                && cached.visible_through == visible_through
                && cached.tails.len() == paginated.len()
                && paginated.iter().all(|thread| {
                    let id = thread["id"].as_str().unwrap_or_default();
                    cached
                        .tails
                        .get(id)
                        .is_some_and(|tail| tail.0 == count(thread))
                })
        });
        let (fetched_at, mut held_tails) = match cached {
            Some(cached) => (cached.fetched_at, cached.tails),
            None => (now, HashMap::new()),
        };
        for thread in paginated {
            let id = thread["id"].as_str().unwrap_or_default().to_owned();
            if !held_tails.contains_key(&id) {
                let Some(tail) = self.tail(reference, thread).await? else {
                    return Ok(None);
                };
                held_tails.insert(id.clone(), (count(thread), tail));
            }
            remarks.extend(held_tails[&id].1.iter().cloned());
        }
        tails.insert(
            group.to_owned(),
            Tails {
                fetched_at,
                visible_through,
                tails: held_tails,
            },
        );
        remarks.sort_by(|left, right| {
            (&left.created_at, &left.id).cmp(&(&right.created_at, &right.id))
        });
        Ok(Some(remarks))
    }

    /// The comments of a review thread past its first page.
    async fn tail(
        &self,
        reference: &Value,
        thread: &Value,
    ) -> Result<Option<Vec<Remark>>, ReadFailure> {
        let mut cursor = thread["nextCommentsCursor"].as_str().map(str::to_owned);
        let held = thread["comments"].as_array().map_or(0, Vec::len) as u64;
        let mut tail: HashMap<String, Remark> = HashMap::new();
        let mut cursors = HashSet::new();
        let mut hidden = 0;
        while let Some(at) = cursor {
            if !cursors.insert(at.clone()) {
                return Ok(None);
            }
            let mut input = reference.clone();
            input["threadId"] = thread["id"].clone();
            input["cursor"] = json!(at);
            let more = self.host.thread_comments(&input).await?;
            for comment in more["comments"].as_array().into_iter().flatten() {
                let mut comment = comment.clone();
                comment["path"] = thread["path"].clone();
                comment["reviewState"] = Value::Null;
                let Ok(remark) = serde_json::from_value::<Remark>(comment) else {
                    return Ok(None);
                };
                tail.insert(remark.id.clone(), remark);
            }
            hidden += more["hiddenCount"].as_u64().unwrap_or_default();
            cursor = more["nextCursor"].as_str().map(str::to_owned);
        }
        let count = thread["commentCount"].as_u64().unwrap_or_default();
        let whole = held + tail.len() as u64 + hidden >= count;
        Ok(whole.then(|| tail.into_values().collect()))
    }

    async fn read_group(
        &self,
        memory: &mut Memory,
        group: Group,
        fingerprint: Option<Fingerprint>,
    ) {
        let now = self.env.clock.now_millis();
        let last = memory.last.get(&group.key);
        let (wanted, activity) = plan(&group, last, fingerprint.as_ref(), now);
        if !wanted {
            return;
        }
        let new_watch = last.is_none_or(|last| {
            let known = |t: &Target| last.watches.contains(&t.watch_key());
            !group.targets.iter().all(known)
        });
        let at_before = last.map(|last| last.at);
        let complete_before = last.is_some_and(|last| last.remarks_complete);
        let mut deferred_through = last.and_then(|last| last.deferred_through);
        let incomplete = last.is_some_and(|last| !last.remarks_complete);
        let remarks_moved = last
            .zip(fingerprint.as_ref())
            .is_some_and(|(last, print)| last.remarks.as_ref() != Some(&print.remarks));
        let mut pending = memory
            .last
            .get_mut(&group.key)
            .and_then(|last| last.pending.take())
            .filter(|_| !new_watch);
        let restart = incomplete && pending.is_none();
        // A new watch or changed remarks needs a fresh view of every tail.
        if new_watch || restart || remarks_moved {
            memory.tails.remove(&group.key);
        }
        let reference = group.reference();
        if fingerprint.is_some() || restart {
            self.host.invalidate(&reference).await;
        }
        let after = pending.as_ref().map(|pending| pending.next.clone());
        let (detail, page) = tokio::join!(self.host.detail(&reference), async {
            match activity {
                true => Some(self.host.activity(&reference, after.as_ref()).await),
                false => None,
            }
        });
        let detail = detail.and_then(|detail| {
            serde_json::from_value::<Detail>(detail).map_err(|error| ReadFailure {
                reason: Reason::Failed,
                detail: error.to_string(),
                operation: "detail",
            })
        });
        let detail = match detail {
            Ok(detail) => detail,
            Err(failure) => {
                // A scan under way goes on from where it was.
                match (pending, memory.last.get_mut(&group.key)) {
                    (Some(pending), Some(last)) => last.pending = Some(pending),
                    _ => {
                        memory.last.remove(&group.key);
                    }
                }
                let key = group.key.clone();
                let unended = self.end_merged(memory, group).await;
                // Transport and host failures can outlast the failure limit;
                // the watch is kept for recovery.
                if unended.targets.is_empty() || failure.reason == Reason::Failed {
                    memory.read_failures.remove(&key);
                    return;
                }
                if matches!(failure.reason, Reason::RateLimited(_)) {
                    return;
                }
                let failures = memory.read_failures.entry(key.clone()).or_default();
                *failures += 1;
                if *failures >= READ_FAILURE_LIMIT {
                    for target in &unended.targets {
                        self.give_up(target, &failure).await;
                    }
                    memory.read_failures.remove(&key);
                }
                return;
            }
        };
        memory.read_failures.remove(&group.key);
        if detail.state != "open" {
            memory.last.remove(&group.key);
            for target in group.targets {
                self.finished(memory, &group.key, target, &detail).await;
            }
            return;
        }
        // A failed comments read leaves the remarks incomplete, so the next pass
        // reads them again; checks, head and conflicts still reach the rules.
        let mut remarks = None;
        let mut reread = false;
        let whole = |page: &Value| {
            page["commentsTruncated"] != true || page["reviewThreadsTruncated"] == false
        };
        match page {
            Some(Err(failure)) => {
                memory.tails.remove(&group.key);
                scan_failed(&mut pending, &failure);
            }
            Some(Ok(page)) if whole(&page) => {
                let next = page.get("nextRemarks").filter(|next| !next.is_null());
                let comments = page["comments"].as_array().map_or(&[][..], Vec::as_slice);
                let stamp = fingerprint
                    .as_ref()
                    .map_or(&group.fingerprint, |print| &print.remarks);
                if let Some(next) = next
                    && pending.is_none()
                {
                    let read_at = page["remarksReadAt"].as_i64().unwrap_or_default();
                    pending = Some(Pending {
                        failures: 0,
                        // Without the host's time, only times seen before this
                        // scan are safe.
                        started_at: read_at.max(deferred_through.unwrap_or_default()),
                        fingerprint: stamp.clone(),
                        next: next.clone(),
                        seen: HashSet::new(),
                        comments: HashMap::new(),
                        review_threads: page["reviewThreads"].clone(),
                    });
                }
                let cursor =
                    next.map(|next| format!("{}\n{}", next["commentsAfter"], next["reviewsAfter"]));
                let repeated = pending
                    .as_ref()
                    .zip(cursor.as_ref())
                    .is_some_and(|(scan, cursor)| scan.seen.contains(cursor));
                // A cycle spoils the scan; a fresh first page may give a
                // usable cursor again.
                if repeated {
                    pending = None;
                } else if let Some(scan) = &mut pending {
                    let through = |t: &Target| millis(&t.watch.remarks_through);
                    let since = group.targets.iter().filter_map(through).min();
                    for comment in comments {
                        let edited = comment["editedAt"].as_str();
                        let at = edited.or_else(|| comment["createdAt"].as_str());
                        if at.and_then(millis) >= since
                            && let Some(id) = comment["id"].as_str()
                        {
                            scan.comments.insert(id.to_owned(), comment.clone());
                        }
                    }
                    if let (Some(next), Some(cursor)) = (next, cursor) {
                        scan.seen.insert(cursor);
                        scan.next = next.clone();
                        scan.failures = 0;
                    }
                }
                if next.is_none() {
                    let gathered: Vec<Value>;
                    let (comments, review_threads) = match &pending {
                        Some(scan) => {
                            gathered = scan.comments.values().cloned().collect();
                            (gathered.as_slice(), &scan.review_threads)
                        }
                        None => (comments, &page["reviewThreads"]),
                    };
                    let reread_ms = match fingerprint {
                        None => QUIET_REREAD_MS,
                        Some(_) => FINGERPRINT_REREAD_MS,
                    };
                    let read = self.remarks(
                        &mut memory.tails,
                        &group.key,
                        &reference,
                        (comments, review_threads),
                        reread_ms,
                    );
                    match read.await {
                        Err(failure) => scan_failed(&mut pending, &failure),
                        Ok(None) => pending = None,
                        Ok(Some(mut read)) => {
                            // A newer tail must not move the watch past an edit
                            // to a page an earlier pass read.
                            if let Some(scan) = pending.take() {
                                let all = read.len();
                                read.retain(|remark| {
                                    let at = millis(remark.active_at()).unwrap_or_default();
                                    if at <= scan.started_at {
                                        return true;
                                    }
                                    deferred_through = deferred_through.max(Some(at));
                                    false
                                });
                                reread = read.len() != all || &scan.fingerprint != stamp;
                            }
                            remarks = Some(read);
                        }
                    }
                }
            }
            _ => {}
        }
        // A fresh host read can still show the commit before the push. Those
        // watches stay unread, so the next pass also reads what they missed.
        let head = detail.head_sha.as_deref();
        let targets: Vec<Target> = group
            .targets
            .into_iter()
            .filter(|t| {
                let Some(pushed) = set(&t.watch.pushed_at) else {
                    return true;
                };
                let watched = t.watch.head_sha.as_ref().map(|sha| sha.as_str());
                watched.is_none()
                    || head.is_some_and(|head| Some(head) != watched)
                    || millis(pushed).is_some_and(|pushed| now - pushed >= PUSH_GRACE_MS)
            })
            .collect();
        let running = detail.checks.iter().any(|c| c.status == "pending");
        let read = LastRead {
            pending,
            deferred_through,
            at: match at_before {
                Some(at) if !activity => at,
                _ => (memory.tails.get(&group.key)).map_or(now, |tails| tails.fetched_at),
            },
            fingerprint: group.fingerprint.clone(),
            in_flight: detail.mergeability == "unknown" || running,
            remarks_complete: match activity {
                true => remarks.is_some() && !reread,
                false => complete_before,
            },
            watches: targets.iter().map(Target::watch_key).collect(),
            // Of talia's hosts these send no change events.
            pending_checks: (running
                && matches!(
                    &*detail.provider,
                    "gitlab"
                        | "forgejo"
                        | "bitbucket"
                        | "azure-devops"
                        | "tanstack-source"
                        | "cursor-origin"
                ))
            .then(|| checks_fingerprint(&detail.checks)),
            status: fingerprint.as_ref().map(|f| f.status.clone()),
            remarks: fingerprint.map(|f| f.remarks),
        };
        memory.last.insert(group.key.clone(), read);
        for target in targets {
            let report = evaluate(&target.watch, &detail, remarks.as_deref(), now);
            if report.changes.is_empty() {
                if !watches_equal(&report.next, &target.watch)
                    && !self.record(&target, Some(report.next), None).await
                {
                    memory.last.remove(&group.key);
                }
                continue;
            }
            let head_sha = report.next.head_sha.as_ref().map(|sha| sha.as_str());
            let wake = message::update(
                target.link.number,
                &target.link.url,
                &detail.base_branch,
                head_sha,
                &report,
            );
            let Some(wake) = wake else {
                continue;
            };
            let includes_remarks = report.changes.iter().any(|c| c.kind() == "remarks");
            // An ending watch keeps what this pass saw, so watching again
            // starts from it.
            let (next, ended) = match report.exhausted {
                true => (None, Some(report.next)),
                false => (Some(report.next), None),
            };
            memory.held.push(Held {
                group: group.key.clone(),
                target,
                next,
                ended,
                wake,
                includes_remarks,
            });
        }
    }
}
