//! Reads linked pull requests and tells their threads what changed
//! (`PullRequestSyncReactor.ts`): every open one a minute, one nobody touches
//! every five, at once what a client, an agent or an event asks for. A merged
//! or closed one settles its threads through the event of the sync.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::future::join_all;
use futures_util::stream;
use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadSettledOverride as Settled, ThreadPullRequestLinkSource as Source,
    ThreadPullRequestStack as Stack,
};
use talia_fold::PullRequestKey;
use talia_kernel::{DispatchOptions, Dispatcher, Env};
use talia_model::{ClientCommand, Command, PullRequestLink, Thread, ThreadId};
use talia_prims::DateTimeUtc;
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

use super::snapshot;
use crate::links::key_of;
use crate::summary::{ReadFailure, Reason};

pub(crate) const SWEEP_MS: u64 = 60_000;
const SLOW_MS: i64 = 15 * 60_000;
/// One that nobody has updated for this long is read less often.
const QUIET_AFTER_MS: i64 = 30 * 60_000;
const QUIET_MS: i64 = 5 * 60_000;
/// One closed for this long is rarely opened again, so it is left alone.
const CLOSED_FINAL_MS: i64 = 24 * 60 * 60_000;
/// How long a failed read waits, then twice as long after each further one.
const BACKOFF_MS: i64 = 60_000;
/// Reads in flight where the host answers many in one request, and where each
/// is a request or a process of its own.
const BATCHED_READS: usize = 100;
const SINGLE_READS: usize = 25;

/// The host as the sync reads it. `reference` is a `PullRequestRef`.
#[async_trait]
pub trait SyncHost: Send + Sync {
    /// A sweep starts: what the reads of the last one shared is forgotten.
    fn sweeping(&self) {}
    /// `pullRequests.summary`, from the background's share of the quota.
    async fn summary(&self, reference: &Value) -> Result<Value, ReadFailure>;
    /// `pullRequests.stack` without the titles of its layers, or null.
    async fn stack(&self, reference: &Value) -> Result<Value, ReadFailure>;
    /// Forgets what was read of the pull request.
    async fn invalidate(&self, reference: &Value);
    /// Whether summaries of this host are read many at a time.
    async fn batches(&self, reference: &Value) -> bool;
}

/// The stored threads with pull requests: not deleted, not archived, the ones
/// longest without a change first.
#[async_trait]
pub trait LinkedThreads: Send + Sync {
    async fn linked(&self, only: Option<&ThreadId>) -> Vec<Thread>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    Requested,
}

struct Entry {
    thread: Arc<Thread>,
    link: PullRequestLink,
    /// The link's snapshot as JSON; null without one.
    snapshot: Value,
}

impl Entry {
    fn stack(&self) -> Option<&Stack> {
        self.link.stack.as_ref()
    }
}

/// The links of one project to one pull request: reads depend on the project's
/// checkout and login.
struct Group {
    key: String,
    link_key: String,
    /// The project and the host, which a rate limit pauses.
    pause: String,
    reference: Value,
    entries: Vec<Entry>,
}

struct Failed {
    retry_at: i64,
    backoff: i64,
}

#[derive(Default)]
struct Memory {
    synced_at: HashMap<String, i64>,
    requested: HashSet<String>,
    /// Pull requests asked for, until the next sweep takes them.
    pending: HashSet<String>,
    /// A burst of requests is one sweep.
    sweep_queued: bool,
    retry_stacks: HashSet<String>,
    failed: HashMap<String, Failed>,
    /// Groups the host does not know, or this server cannot read.
    missing: HashSet<String>,
    paused_until: HashMap<String, i64>,
}

/// What one sweep knows beyond its threads.
struct Pass<'a> {
    groups: &'a [Group],
    now: i64,
    linked: Mutex<HashSet<String>>,
    /// The stacks read in this sweep, so that a layer another one flags is
    /// compared with them and not with what is about to be replaced.
    stacks: Mutex<HashMap<String, Option<Stack>>>,
    /// Threads are changed one after another.
    writes: tokio::sync::Mutex<()>,
    skips: Mutex<IndexMap<String, (usize, String)>>,
}

/// Keeps linked pull requests as their host has them.
pub struct Syncer {
    host: Arc<dyn SyncHost>,
    pub(super) threads: Arc<dyn LinkedThreads>,
    pub(super) dispatcher: Arc<dyn Dispatcher>,
    env: Env,
    memory: Mutex<Memory>,
    /// Threads that ran a command which closes a pull request in this run, and
    /// the commands already read for.
    closes: Mutex<HashMap<ThreadId, HashSet<String>>>,
    sweeps: tokio::sync::Mutex<()>,
    queued: watch::Sender<usize>,
    stopping: CancellationToken,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn text_of(key: &PullRequestKey) -> String {
    format!("{}/{}#{}", key.host, key.repository, key.number)
}

fn unsettled(thread: &Thread) -> bool {
    thread.settled_override != Some(Settled::Settled) && thread.settled_at.is_none()
}

/// The links of a thread that are shown: an unlinked one leaves a tombstone.
fn shown(thread: &Thread) -> impl Iterator<Item = &PullRequestLink> {
    let links = thread.pull_requests.iter().flatten().flatten();
    links.filter(|link| link.source != Source::StackDismissed)
}

/// `isActiveEntry`: a side chat's copy of its parent's link is read only while
/// the parent's is, unless it is watched.
fn active(entry: &Entry, group: &Group) -> bool {
    if !unsettled(&entry.thread) {
        return false;
    }
    let lineage = &entry.thread.lineage;
    if lineage.side_chat != Some(Some(true)) || matches!(entry.link.watch, Some(Some(_))) {
        return true;
    }
    let parent = group.entries.iter().find(|candidate| {
        Some(&candidate.thread.id) == lineage.parent_thread_id.as_ref()
            && candidate.thread.id != entry.thread.id
            && candidate.link.linked_at == entry.link.linked_at
    });
    parent.is_none_or(|parent| active(parent, group))
}

fn millis(value: &Value) -> Option<i64> {
    DateTimeUtc::parse(value.as_str()?).map(DateTimeUtc::millis)
}

/// Stack ids are unique only within a repository.
fn native_key(link: &PullRequestLink, stack: &Stack) -> String {
    let key = key_of(link);
    format!("{}/{}#stack:{}", key.host, key.repository, stack.id)
}

fn grouped(threads: Vec<Thread>) -> Vec<Group> {
    let mut groups: IndexMap<String, Group> = IndexMap::new();
    for thread in threads {
        let thread = Arc::new(thread);
        for link in shown(&thread) {
            let link_key = key_of(link);
            let text = text_of(&link_key);
            let key = format!("{}\0{text}", thread.project_id);
            let group = groups.entry(key.clone()).or_insert_with(|| Group {
                key,
                link_key: text,
                pause: format!("{}\0{}", thread.project_id, link_key.host),
                reference: json!({
                    "projectId": thread.project_id,
                    "host": link_key.host,
                    "repository": link.repository,
                    "number": link.number,
                }),
                entries: Vec::new(),
            });
            let snapshot = link.snapshot.as_ref();
            let snapshot = snapshot.and_then(|snapshot| serde_json::to_value(snapshot).ok());
            group.entries.push(Entry {
                thread: Arc::clone(&thread),
                link: link.clone(),
                snapshot: snapshot.unwrap_or_default(),
            });
        }
    }
    groups.into_values().collect()
}

impl Memory {
    /// Takes what was asked for, and forgets what is linked no more.
    fn begin(&mut self, groups: &[Group], now: i64) {
        for group in groups {
            if self.pending.contains(&group.link_key) {
                self.requested.insert(group.key.clone());
                // It is read at once; a failure backs off further than before.
                if let Some(failed) = self.failed.get_mut(&group.key) {
                    failed.retry_at = now;
                }
            }
        }
        self.pending.clear();
        let known: HashSet<&str> = groups.iter().map(|group| group.key.as_str()).collect();
        self.synced_at.retain(|key, _| known.contains(key.as_str()));
        self.retry_stacks.retain(|key| known.contains(key.as_str()));
        self.failed.retain(|key, _| known.contains(key.as_str()));
        self.missing.retain(|key| known.contains(key.as_str()));
        self.requested.retain(|key| known.contains(key.as_str()));
    }

    fn due(&self, group: &Group, now: i64) -> bool {
        let key = &group.key;
        if self.failed.get(key).is_some_and(|it| it.retry_at > now) {
            return false;
        }
        if self.requested.contains(key) {
            return true;
        }
        let entries: Vec<&Entry> = group
            .entries
            .iter()
            .filter(|entry| active(entry, group))
            .collect();
        if entries.is_empty() {
            return false;
        }
        let since = self
            .synced_at
            .get(key)
            .map_or(i64::MAX, |last| now.saturating_sub(*last));
        if self.missing.contains(key) {
            return since >= SLOW_MS;
        }
        if self.retry_stacks.contains(key) || entries.iter().any(|entry| entry.snapshot.is_null()) {
            return true;
        }
        let ended = |entry: &&Entry| match entry.snapshot["state"].as_str() {
            // Without the time a merge cannot settle a thread.
            Some("merged") => !entry.snapshot["mergedAt"].is_null(),
            Some("closed") => millis(&entry.snapshot["closedAt"])
                .is_some_and(|closed| now.saturating_sub(closed) >= CLOSED_FINAL_MS),
            _ => false,
        };
        if entries.iter().all(ended) {
            return false;
        }
        let mut open = entries
            .iter()
            .filter(|entry| entry.snapshot["state"] == "open")
            .peekable();
        if open.peek().is_none() {
            return since >= SLOW_MS;
        }
        let quiet = open.all(|entry| {
            millis(&entry.snapshot["updatedAt"])
                .is_some_and(|updated| now.saturating_sub(updated) >= QUIET_AFTER_MS)
        });
        !quiet || since >= QUIET_MS
    }

    fn paused(&self, pause: &str, now: i64) -> bool {
        self.paused_until
            .get(pause)
            .is_some_and(|until| *until > now)
    }

    fn failed(&mut self, group: &Group, failure: &ReadFailure, now: i64) {
        if let Reason::RateLimited(Some(retry_at)) = failure.reason {
            let until = self.paused_until.entry(group.pause.clone()).or_default();
            *until = retry_at.max(*until);
            return;
        }
        let previous = self.failed.get(&group.key);
        let backoff = previous.map_or(BACKOFF_MS, |it| (it.backoff * 2).min(SLOW_MS));
        let retry_at = now + backoff;
        self.failed
            .insert(group.key.clone(), Failed { retry_at, backoff });
    }
}

impl Syncer {
    pub fn new(
        host: Arc<dyn SyncHost>,
        threads: Arc<dyn LinkedThreads>,
        dispatcher: Arc<dyn Dispatcher>,
        env: Env,
        stopping: CancellationToken,
    ) -> Self {
        Self {
            host,
            threads,
            dispatcher,
            env,
            memory: Mutex::default(),
            closes: Mutex::default(),
            sweeps: tokio::sync::Mutex::default(),
            queued: watch::Sender::new(0),
            stopping,
        }
    }

    /// Reads every linked pull request that is due.
    pub async fn sweep(&self) {
        let _turn = self.sweeps.lock().await;
        self.pass(Scope::All).await;
    }

    /// Reads these pull requests at once, ended ones too; a host at its rate
    /// limit is asked when the pause ends. The reads go on by themselves.
    pub fn request(self: &Arc<Self>, keys: impl IntoIterator<Item = PullRequestKey>) {
        // Collected first: what picks the keys may look at the memory too.
        let keys: Vec<String> = keys
            .into_iter()
            .map(|key| {
                // As the links have it.
                let key =
                    talia_fold::pull_request_key(&key.host, &key.repository, key.number, None);
                text_of(&key)
            })
            .collect();
        {
            let mut memory = lock(&self.memory);
            let before = memory.pending.len();
            memory.pending.extend(keys);
            if memory.sweep_queued || memory.pending.len() == before {
                return;
            }
            memory.sweep_queued = true;
        }
        self.queued.send_modify(|queued| *queued += 1);
        let syncer = Arc::clone(self);
        tokio::spawn(async move {
            let stopping = syncer.stopping.clone();
            let read = async {
                let _turn = syncer.sweeps.lock().await;
                lock(&syncer.memory).sweep_queued = false;
                syncer.pass(Scope::Requested).await;
            };
            stopping.run_until_cancelled(read).await;
            syncer.queued.send_modify(|queued| *queued -= 1);
        });
    }

    /// Waits until what was requested has been read.
    pub async fn drain(&self) {
        // The sender lives as long as this borrow.
        let _ = self
            .queued
            .subscribe()
            .wait_for(|queued| *queued == 0)
            .await;
    }

    async fn pass(&self, scope: Scope) {
        self.host.sweeping();
        let groups = grouped(self.threads.linked(None).await);
        let now = self.env.clock.now_millis();
        lock(&self.memory).begin(&groups, now);
        let pass = Pass {
            groups: &groups,
            now,
            linked: Mutex::default(),
            stacks: Mutex::default(),
            writes: tokio::sync::Mutex::default(),
            skips: Mutex::default(),
        };
        let mut hosts: IndexMap<&str, Vec<&Group>> = IndexMap::new();
        for group in &groups {
            if scope == Scope::All || lock(&self.memory).requested.contains(&group.key) {
                hosts.entry(&group.pause).or_default().push(group);
            }
        }
        let batched = Semaphore::new(BATCHED_READS);
        let single = Semaphore::new(SINGLE_READS);
        join_all(hosts.into_iter().map(|(pause, groups)| {
            let (pass, batched, single) = (&pass, &batched, &single);
            async move {
                let waiting = {
                    let memory = lock(&self.memory);
                    !memory.paused(pause, now) && groups.iter().any(|it| memory.due(it, now))
                };
                if !waiting {
                    return;
                }
                let (width, slots) = match self.host.batches(&groups[0].reference).await {
                    true => (BATCHED_READS, batched),
                    false => (SINGLE_READS, single),
                };
                stream::iter(groups)
                    .for_each_concurrent(width, |group| self.read_if_due(pass, group, slots))
                    .await;
            }
        }))
        .await;
        for (reason, (count, key)) in lock(&pass.skips).drain(..) {
            tracing::warn!(count, key, reason, "pull request sync skipped");
        }
    }

    /// Judged once a slot is free, so that what a layer of the same stack found
    /// meanwhile and a pause count.
    async fn read_if_due(&self, pass: &Pass<'_>, group: &Group, slots: &Semaphore) {
        // Never closed, so this only waits.
        let Ok(_slot) = slots.acquire().await else {
            return;
        };
        {
            let memory = lock(&self.memory);
            let started = self.env.clock.now_millis();
            if !memory.due(group, pass.now) || memory.paused(&group.pause, started) {
                return;
            }
        }
        if let Err(failure) = self.sync_group(pass, group).await {
            lock(&self.memory).failed(group, &failure, pass.now);
            let mut skips = lock(&pass.skips);
            let skip = skips
                .entry(failure.detail)
                .or_insert_with(|| (0, group.key.clone()));
            skip.0 += 1;
        }
    }

    async fn sync_group(&self, pass: &Pass<'_>, group: &Group) -> Result<(), ReadFailure> {
        let (key, reference) = (&group.key, &group.reference);
        let requested = lock(&self.memory).requested.contains(key);
        // A held answer would hand back the same gap, or the list of layers
        // that is being read again.
        let without_time = group
            .entries
            .iter()
            .any(|it| it.snapshot["state"] == "merged" && it.snapshot["mergedAt"].is_null());
        let forget = requested || without_time || lock(&self.memory).retry_stacks.contains(key);
        if forget {
            self.host.invalidate(reference).await;
        }
        let summary = match self.host.summary(reference).await {
            Ok(summary) => summary,
            Err(failure) => {
                // Asking again in a minute changes nothing about these.
                if matches!(
                    failure.reason,
                    Reason::NotFound
                        | Reason::MissingTool
                        | Reason::Unauthenticated
                        | Reason::Unsupported
                ) {
                    let mut memory = lock(&self.memory);
                    memory.missing.insert(key.clone());
                    memory.synced_at.insert(key.clone(), pass.now);
                    memory.requested.remove(key);
                }
                return Err(failure);
            }
        };
        lock(&self.memory).missing.remove(key);
        let fields = snapshot::of_summary(&summary);
        let provider = &summary["provider"];
        let differs = |entry: &Entry| {
            let known = snapshot::with_known_mergeability(&entry.snapshot, &fields, provider);
            let number = entry.stack().map(|stack| stack.number);
            entry.snapshot.is_null()
                || !snapshot::equal(&entry.snapshot, &known)
                || summary
                    .get("stack")
                    .is_some_and(|stack| stack["number"].as_u64() != number)
        };
        let retried = lock(&self.memory).retry_stacks.contains(key);
        let needs_stack = requested || retried || group.entries.iter().any(differs);
        let unstacked = summary.get("stack").is_some_and(Value::is_null)
            && group.entries.iter().all(|entry| entry.stack().is_none());
        // Another layer can ask for this one while its summary is read.
        if !forget && retried && !unstacked {
            self.host.invalidate(reference).await;
        }
        let mut fetched = None;
        if needs_stack {
            // Before the read: a request that comes during it stands.
            lock(&self.memory).retry_stacks.remove(key);
            let stack = if unstacked {
                None
            } else {
                match self.read_stack(reference).await {
                    Ok(stack) => stack,
                    Err(failure) => {
                        lock(&self.memory).retry_stacks.insert(key.clone());
                        if matches!(failure.reason, Reason::RateLimited(Some(_))) {
                            return Err(failure);
                        }
                        let error = failure.detail;
                        tracing::warn!(key, error, "pull request stack lookup failed");
                        return Ok(());
                    }
                }
            };
            self.flag_layers(pass, group, stack.as_ref());
            fetched = Some(stack);
        }
        {
            // The host answered, whatever becomes of the commands below.
            let mut memory = lock(&self.memory);
            memory.synced_at.insert(key.clone(), pass.now);
            memory.failed.remove(key);
            memory.requested.remove(key);
        }
        for entry in &group.entries {
            let _turn = pass.writes.lock().await;
            let synced = self
                .sync_entry(pass, entry, &fields, fetched.as_ref(), &summary)
                .await;
            if let Err(error) = synced {
                lock(&self.memory).retry_stacks.insert(key.clone());
                let thread = &entry.thread.id;
                tracing::warn!(%thread, key, error, "pull request sync skipped");
            }
        }
        Ok(())
    }

    async fn read_stack(&self, reference: &Value) -> Result<Option<Stack>, ReadFailure> {
        let mut stack = self.host.stack(reference).await?;
        if stack.is_null() {
            return Ok(None);
        }
        stack["kind"] = json!("native");
        serde_json::from_value(stack)
            .map(Some)
            .map_err(|error| ReadFailure {
                reason: Reason::Failed,
                detail: error.to_string(),
                operation: "stack",
            })
    }

    /// New layers leave the other pull requests of a stack as they were, so
    /// those with another list of layers are read again. Only of the same
    /// project: another login can see lists that never agree.
    fn flag_layers(&self, pass: &Pass<'_>, group: &Group, fetched: Option<&Stack>) {
        let mut stacks = lock(&pass.stacks);
        stacks.insert(group.key.clone(), fetched.cloned());
        let Some(fetched) = fetched else {
            return;
        };
        let first = &group.entries[0];
        let native = native_key(&first.link, fetched);
        for other in pass.groups {
            if other.key == group.key
                || other.entries[0].thread.project_id != first.thread.project_id
            {
                continue;
            }
            let read = stacks.get(&other.key);
            let stale = other.entries.iter().any(|entry| {
                let stack = match read {
                    Some(read) => read.as_ref(),
                    None => entry.stack(),
                };
                stack.is_some_and(|stack| {
                    native_key(&entry.link, stack) == native
                        && !snapshot::same_layers(stack, fetched)
                })
            });
            if stale {
                lock(&self.memory).retry_stacks.insert(other.key.clone());
            }
        }
    }

    async fn sync_entry(
        &self,
        pass: &Pass<'_>,
        entry: &Entry,
        fields: &Value,
        fetched: Option<&Option<Stack>>,
        summary: &Value,
    ) -> Result<(), String> {
        let (thread, link) = (&entry.thread, &entry.link);
        let provider = &summary["provider"];
        let mut fields = snapshot::with_known_mergeability(&entry.snapshot, fields, provider);
        let next = fetched.map_or(entry.stack(), Option::as_ref);
        let url = snapshot::host_url(link, summary);
        let changed = url.is_some()
            || entry.snapshot.is_null()
            || !snapshot::equal(&entry.snapshot, &fields)
            || entry.stack() != next;
        let host = key_of(link).host;
        // The layers before a merge that settles the thread; a settled thread
        // gets no new links.
        let layers = fetched.and_then(Option::as_ref).map(|stack| &stack.layers);
        for layer in layers.into_iter().flatten() {
            if !unsettled(thread) {
                break;
            }
            let key =
                talia_fold::pull_request_key(&host, link.repository.as_str(), layer.number, None);
            let once = format!("{}:{}", thread.id, text_of(&key));
            // A dismissed layer is there, so it does not come back.
            let mut held = thread.pull_requests.iter().flatten().flatten();
            if lock(&pass.linked).contains(&once) || held.any(|held| key_of(held) == key) {
                continue;
            }
            let from = url.as_deref().unwrap_or(link.url.as_str());
            let Some(layer_url) = snapshot::sibling_url(from, layer.number) else {
                continue;
            };
            let uuid = self.env.uuids.v4();
            self.dispatch(json!({
                "type": "thread.pull-request.link",
                "commandId": format!("server:pr-stack-link:{}:{uuid}", thread.id),
                "threadId": thread.id,
                "host": host,
                "repository": link.repository,
                "number": layer.number,
                "url": layer_url,
                "source": "stack",
            }))
            .await?;
            lock(&pass.linked).insert(once);
        }
        if !changed {
            return Ok(());
        }
        let synced_at = DateTimeUtc::from_millis(pass.now).ok_or("the time is out of range")?;
        fields["syncedAt"] = json!(synced_at.format_iso());
        let uuid = self.env.uuids.v4();
        let mut command = json!({
            "type": "thread.pull-request-link.sync",
            "commandId": format!("server:pr-sync:{}:{uuid}", thread.id),
            "threadId": thread.id,
            "host": host,
            "repository": link.repository,
            "number": link.number,
            "snapshot": fields,
            "stack": next,
        });
        if let Some(url) = url {
            command["url"] = json!(url);
        }
        self.dispatch(command).await
    }

    pub(super) async fn dispatch(&self, command: Value) -> Result<(), String> {
        let command: ClientCommand =
            serde_json::from_value(command).map_err(|error| error.to_string())?;
        self.dispatcher
            .dispatch(Command::from(command), DispatchOptions::default())
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Reads links that were never read (`requestUnsyncedLinks`), but for those
    /// the host did not know: relinks must not ask for them each time.
    pub async fn request_unsynced(self: &Arc<Self>, thread: &ThreadId, links: &[PullRequestLink]) {
        let unsynced: Vec<PullRequestKey> = links
            .iter()
            .filter(|link| link.source != Source::StackDismissed && link.snapshot.is_none())
            .map(key_of)
            .collect();
        if unsynced.is_empty() {
            return;
        }
        let any_missing = !lock(&self.memory).missing.is_empty();
        let project = match any_missing {
            true => {
                let found = self.threads.linked(Some(thread)).await;
                found.first().map(|thread| thread.project_id.clone())
            }
            false => None,
        };
        let known = |key: &PullRequestKey| {
            project.as_ref().is_none_or(|project| {
                let group = format!("{project}\0{}", text_of(key));
                !lock(&self.memory).missing.contains(&group)
            })
        };
        self.request(unsynced.into_iter().filter(known));
    }

    /// Reads the thread's links that are not merged (`refreshUnmergedLinks`).
    pub async fn refresh_unmerged(self: &Arc<Self>, thread: &ThreadId) {
        let threads = self.threads.linked(Some(thread)).await;
        let unmerged = threads.iter().flat_map(shown).filter(|link| {
            use talia_contracts::PullRequestState::{Closed, Open};
            let state = link.snapshot.as_ref().map(|snapshot| snapshot.state);
            matches!(state, Some(Open | Closed))
        });
        self.request(unmerged.map(key_of));
    }

    /// A command that closes a pull request ran. True the first time it is seen
    /// ended: the host sends no word of what its tool did.
    pub(super) fn closes(&self, thread: &ThreadId, item: &str, ended: bool) -> bool {
        let mut closes = lock(&self.closes);
        let items = closes.entry(thread.clone()).or_default();
        ended && items.insert(item.to_owned())
    }

    /// The thread's run ended. True if such a command ran in it: a merge can
    /// come after its command, as with `--auto`.
    pub(super) fn run_ended(&self, thread: &ThreadId) -> bool {
        lock(&self.closes).remove(thread).is_some()
    }
}
