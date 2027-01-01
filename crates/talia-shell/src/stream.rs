//! `orchestration.subscribeShell` (`ws.ts` `subscribeOrchestrationV2Shell`):
//! a snapshot, or the changes since the client's cursor, `synchronized`, then
//! the rows of whatever changes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt as _};
use serde::Deserialize as _;
use serde_json::json;
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed, Streaming};
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2SubscribeShellInput,
};
use talia_kernel::{EventFilter, EventSink, Subscription};
use talia_model::{EventBody, StoredEvent, TurnItem};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::identified;
use crate::read::{self, Select};
use crate::view::{Item, View};
use crate::{Form, ProjectChange, ReadError, Shell, ShellReader, Trims, missed};

const BATCH_SIZE: usize = 512;
/// How long a batch waits for more changes to the same rows.
const BATCH_WINDOW: Duration = Duration::from_millis(50);
const LOOKUP_BATCH_SIZE: usize = 64;
/// Repository lookups wait beside the rows, not with them: upstream has a stream
/// of their own for them, and what is ready first is sent first.
const LOOKUP_WINDOW: Duration = Duration::from_millis(25);

/// Changes a client has guessed ahead of and waits to see confirmed.
const ACKNOWLEDGED: [&str; 11] = [
    "thread.settled",
    "thread.unsettled",
    "thread.snoozed",
    "thread.unsnoozed",
    "thread.auto-settle-set",
    "thread.pinned",
    "thread.unpinned",
    "thread.pin-reordered",
    "thread.active-reordered",
    "thread.model-selection-updated",
    "thread.provider-switched",
];

/// An event a subagent's row does not show (`isSubagentTranscriptEvent`).
fn is_transcript(body: &EventBody) -> bool {
    match body {
        // These can change whether the thread waits on the user.
        EventBody::TurnItemUpdated(item) => !matches!(
            &**item,
            TurnItem::UserMessage(_) | TurnItem::SecretRequest(_) | TurnItem::LinkRequest(_)
        ),
        // A provider's own subagent has a runless root turn as its activity.
        EventBody::NodeUpdated(node) => node.kind != NodeKind::RootTurn || node.run_id.is_some(),
        EventBody::ProviderTurnUpdated(_) | EventBody::MessageUpdated(_) => true,
        _ => false,
    }
}

/// `shouldPublishShellApplicationEvent`.
fn publishes(stored: &StoredEvent, subagents: &mut HashSet<String>) -> bool {
    let thread = stored.event.thread_id.as_str();
    match &stored.event.body {
        EventBody::ThreadCreated(created) => {
            if created.lineage.relationship_to_parent == Some(Relationship::Subagent) {
                subagents.insert(thread.to_owned());
            }
            true
        }
        EventBody::ThreadDeleted(_) => true,
        body => !(subagents.contains(thread) && is_transcript(body)),
    }
}

enum Change {
    Thread(Arc<StoredEvent>),
    Project(Box<ProjectChange>),
    /// The repository of this folder was looked up.
    Identified(String),
}

/// What a thread's row is sent for.
#[derive(Clone, Copy, Default)]
struct ThreadChange {
    /// Its latest change.
    sequence: i64,
    acknowledges: bool,
}

/// The last change of each thread and project.
#[derive(Default)]
struct Batch {
    threads: HashMap<String, ThreadChange>,
    projects: HashMap<String, ProjectChange>,
    identified: Vec<String>,
}

impl Batch {
    /// The rows that changed; lookups are not counted.
    fn len(&self) -> usize {
        self.threads.len() + self.projects.len()
    }
}

/// What has changed and was not sent yet. Of an event only its number and thread
/// stay, and a newer one takes the place of an older one. So it cannot outgrow the
/// list itself, however long the client takes (`bufferLatestLiveStream`; upstream
/// holds whole rows and gives up at 1,000 of them).
#[derive(Default)]
struct Pending {
    batch: Batch,
    subagents: HashSet<String>,
    /// Nothing more comes.
    ended: bool,
}

impl Pending {
    fn add(&mut self, change: Change) {
        match change {
            Change::Thread(stored) => {
                if publishes(&stored, &mut self.subagents) {
                    let id = stored.event.thread_id.as_str().to_owned();
                    let thread = self.batch.threads.entry(id).or_default();
                    thread.sequence = thread.sequence.max(stored.sequence);
                    thread.acknowledges |= ACKNOWLEDGED.contains(&stored.event.body.kind());
                }
            }
            Change::Project(change) => {
                let id = change.project_id.clone();
                self.batch.projects.insert(id, *change);
            }
            Change::Identified(root) => {
                if !self.batch.identified.contains(&root) {
                    self.batch.identified.push(root);
                }
            }
        }
    }

    /// The oldest changes. All that is left is newer, so a client that has these
    /// can come back with the last of their sequences and misses nothing.
    fn take(&mut self) -> Batch {
        let mut all = std::mem::take(&mut self.batch);
        self.batch.identified = std::mem::take(&mut all.identified);
        if all.len() > BATCH_SIZE {
            let threads = all.threads.values().map(|thread| thread.sequence);
            let projects = all.projects.values().map(|project| project.sequence);
            let mut sequences: Vec<i64> = threads.chain(projects).collect();
            let (_, last, _) = sequences.select_nth_unstable(BATCH_SIZE - 1);
            let last = *last;
            let later = all.threads.extract_if(|_, thread| thread.sequence > last);
            self.batch.threads = later.collect();
            let later = all
                .projects
                .extract_if(|_, project| project.sequence > last);
            self.batch.projects = later.collect();
        }
        all
    }

    /// The folders whose lookups came first.
    fn take_lookups(&mut self) -> Batch {
        let count = self.batch.identified.len().min(LOOKUP_BATCH_SIZE);
        Batch {
            identified: self.batch.identified.drain(..count).collect(),
            ..Batch::default()
        }
    }
}

/// When what has gathered of each kind is to be sent.
#[derive(Default)]
struct Due {
    rows: Option<Instant>,
    lookups: Option<Instant>,
}

/// [`Pending`], and the bell for who waits for it.
#[derive(Default)]
struct Queue {
    pending: Mutex<Pending>,
    changed: Notify,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes every change as soon as it is there. Ends only with an error.
    async fn fill(&self, mut changes: BoxStream<'static, Feed>) -> ReadError {
        while let Some(change) = changes.next().await {
            match change {
                Ok(change) => self.lock().add(change),
                Err(error) => return error,
            }
            self.changed.notify_one();
        }
        self.lock().ended = true;
        self.changed.notify_one();
        std::future::pending().await
    }

    /// The rows or the lookups, whichever is ready first, each a window after the
    /// first of its kind was seen. `None` once all is sent and nothing more comes.
    async fn next(&self, due: &mut Due) -> Option<Batch> {
        loop {
            let wake = {
                let mut pending = self.lock();
                let now = Instant::now();
                let rows = pending.batch.len();
                let lookups = pending.batch.identified.len();
                if rows > 0 {
                    due.rows.get_or_insert(now + BATCH_WINDOW);
                }
                if lookups > 0 {
                    due.lookups.get_or_insert(now + LOOKUP_WINDOW);
                }
                let ended = pending.ended;
                let ready = |at: &Instant, full| ended || full || *at <= now;
                let rows = due.rows.filter(|at| ready(at, rows >= BATCH_SIZE));
                let lookups = due
                    .lookups
                    .filter(|at| ready(at, lookups >= LOOKUP_BATCH_SIZE));
                if lookups.is_some_and(|at| rows.is_none_or(|rows| at <= rows)) {
                    due.lookups = None;
                    return Some(pending.take_lookups());
                }
                if rows.is_some() {
                    due.rows = None;
                    return Some(pending.take());
                }
                if ended {
                    return None;
                }
                due.rows.into_iter().chain(due.lookups).min()
            };
            match wake {
                Some(at) => {
                    let _ = tokio::time::timeout_at(at, self.changed.notified()).await;
                }
                None => self.changed.notified().await,
            }
        }
    }
}

/// Why a subscription ended early.
enum Ended {
    Gone,
    Failed(ReadError),
}

impl From<SinkClosed> for Ended {
    fn from(_: SinkClosed) -> Self {
        Self::Gone
    }
}

impl From<ReadError> for Ended {
    fn from(error: ReadError) -> Self {
        Self::Failed(error)
    }
}

pub(crate) fn snapshot_error(message: &str) -> RpcError {
    RpcError::Fail(json!({
        "_tag": "OrchestrationV2GetShellSnapshotError",
        "message": message,
    }))
}

pub(crate) struct SubscribeShell {
    pub reader: ShellReader,
    pub events: Arc<dyn EventSink>,
}

async fn shells_of(
    reader: &ShellReader,
    ids: Vec<String>,
) -> Result<BTreeMap<String, Shell>, ReadError> {
    let select = Select {
        ids: Some(ids),
        ..Select::default()
    };
    let shells = reader
        .store
        .read(move |conn| read::shells(conn, &select))
        .await?;
    Ok(shells
        .into_iter()
        .map(|shell| (shell.id().to_owned(), shell))
        .collect())
}

struct Subscriber<'a> {
    service: &'a SubscribeShell,
    sink: &'a mut dyn RpcSink,
    view: View,
    trims: Trims,
    queue: Arc<Queue>,
    /// Taken from the start, so that a lookup that ends while the first
    /// snapshot is read is not missed.
    resolutions: BoxStream<'static, String>,
}

impl Subscriber<'_> {
    async fn send(&mut self, items: Vec<Item>) -> Result<(), Ended> {
        let now = self.service.reader.clock.now_millis();
        let mut written = Vec::new();
        for item in items {
            if self.view.needs_snapshot(&item) {
                let fresh = self.service.reader.subscriber_snapshot(self.trims).await?;
                // Those that began meanwhile are known already.
                self.queue.lock().subagents.extend(fresh.subagent_ids);
                written.extend(self.view.write(Item::Snapshot(fresh.body), now));
            }
            written.extend(self.view.write(item, now));
        }
        if !written.is_empty() {
            self.sink.send(written).await?;
        }
        Ok(())
    }

    /// The rows as they are now, in the order of their latest change.
    async fn items(&mut self, batch: Batch) -> Result<Vec<Item>, ReadError> {
        let Batch {
            threads,
            projects,
            identified,
        } = batch;
        let mut items: Vec<(i64, Item)> = Vec::new();
        for change in projects.into_values() {
            let sequence = change.sequence;
            let item = match change.project {
                Some(mut project) => {
                    // Its lookup may have ended since the change was read, and
                    // its frame gone out before a client knew the project.
                    if let Some(projects) = &self.service.reader.projects {
                        projects.identify_known(&mut project);
                    }
                    Item::ProjectUpdated {
                        sequence,
                        project: serde_json::to_value(project)?,
                    }
                }
                None => Item::ProjectRemoved {
                    sequence,
                    project_id: change.project_id,
                },
            };
            items.push((sequence, item));
        }
        if !threads.is_empty() {
            let ids = threads.keys().cloned().collect();
            let mut shells = shells_of(&self.service.reader, ids).await?;
            for (thread_id, change) in threads {
                let ThreadChange {
                    sequence,
                    acknowledges,
                } = change;
                // An archived thread leaves the list as a deleted one does.
                let shell = shells.remove(&thread_id).filter(|s| !s.is_archived());
                let item = match shell {
                    Some(shell) => Item::ThreadUpdated {
                        sequence,
                        shell,
                        acknowledges,
                    },
                    None => Item::ThreadRemoved {
                        sequence,
                        thread_id,
                    },
                };
                items.push((sequence, item));
            }
        }
        items.sort_by_key(|(sequence, _)| *sequence);
        let mut items: Vec<Item> = items.into_iter().map(|(_, item)| item).collect();
        if !identified.is_empty() {
            let reader = &self.service.reader;
            let sequence = reader.store.read(read::latest_sequence).await?;
            let (listed, _) = reader.projects().await?;
            let body = identified::projects_only(sequence, listed);
            items.push(Item::Identities {
                snapshot: identified::frame(&body, &identified),
                roots: identified,
            });
        }
        Ok(items)
    }

    /// The rows of what changed, for a client that holds those from before.
    async fn missed(&mut self, missed: missed::Missed) -> Result<Vec<Item>, ReadError> {
        self.queue.lock().subagents = missed.subagents;
        let mut batch = Batch::default();
        for (id, sequence) in missed.threads {
            let change = ThreadChange {
                sequence,
                // A client that comes back has no row to compare with.
                acknowledges: true,
            };
            batch.threads.insert(id, change);
        }
        if let (false, Some(projects)) = (missed.projects.is_empty(), &self.service.reader.projects)
        {
            let listed = projects.list().await.map_err(ReadError::Projects)?;
            for (project_id, sequence) in missed.projects {
                let project = listed.iter().find(|it| it.id.as_str() == project_id);
                let change = ProjectChange {
                    sequence,
                    project: project.cloned(),
                    project_id: project_id.clone(),
                };
                batch.projects.insert(project_id, change);
            }
        }
        self.items(batch).await
    }

    /// Every change after `after`.
    fn changes(&mut self, after: i64) -> BoxStream<'static, Feed> {
        let subscription = Subscription {
            after_sequence: after,
            filter: EventFilter::All,
            // `Queue::fill` takes each event at once and keeps none.
            bounded: false,
            ..Subscription::default()
        };
        let threads = self.service.events.subscribe(subscription);
        let threads = threads.map(|event| event.map(Change::Thread).map_err(ReadError::Events));
        let projects = match &self.service.reader.projects {
            Some(projects) => projects
                .changes(after)
                .map(|change| {
                    let change = change.map(|change| Change::Project(Box::new(change)));
                    change.map_err(ReadError::Projects)
                })
                .boxed(),
            None => stream::pending().boxed(),
        };
        let resolutions = std::mem::replace(&mut self.resolutions, stream::pending().boxed());
        let resolutions = resolutions.map(|root| Ok(Change::Identified(root)));
        stream::select(stream::select(threads, projects), resolutions).boxed()
    }

    /// Sends the changes a batch at a time. While the client takes one, the next
    /// gathers.
    async fn follow(&mut self, after: i64) -> Result<(), Ended> {
        let queue = Arc::clone(&self.queue);
        let changes = self.changes(after);
        let send = async {
            let mut due = Due::default();
            while let Some(batch) = queue.next(&mut due).await {
                let items = self.items(batch).await?;
                self.send(items).await?;
            }
            Ok(())
        };
        tokio::select! {
            error = queue.fill(changes) => Err(error.into()),
            sent = send => sent,
        }
    }

    /// The first chunk, and where the live changes start. `None` once the
    /// stream is over.
    async fn start(
        &mut self,
        input: &OrchestrationV2SubscribeShellInput,
        run: Option<&str>,
    ) -> Result<Option<i64>, Ended> {
        let service = self.service;
        let reader = &service.reader;
        let now = reader.run().filter(|now| run != Some(*now));
        let now = now.map(str::to_owned);
        let marker = |through| {
            let is_wanted = input.request_completion_marker == Some(true);
            is_wanted.then_some(Item::Synchronized { through, run: now })
        };
        if let Some(after) = input.after_sequence {
            let after = i64::try_from(after).unwrap_or(i64::MAX);
            let missed = if reader.holds(after, run) {
                let store = &reader.store;
                store.read(move |conn| missed::since(conn, after)).await?
            } else {
                None
            };
            if let Some(missed) = missed {
                let head = missed.through;
                let (listed, resolved) = self.service.reader.projects().await?;
                let known = input.known_project_identities.as_deref();
                let roots = identified::for_resume(&listed, resolved, known)?;
                let mut items = Vec::new();
                if !roots.is_empty() {
                    let body = identified::projects_only(head, listed);
                    items.push(Item::Identities {
                        snapshot: identified::frame(&body, &roots),
                        roots,
                    });
                }
                items.extend(self.missed(missed).await?);
                items.extend(marker(Some(head)));
                self.send(items).await?;
                return Ok(Some(head));
            }
            if input.http_snapshot_fallback.is_some() {
                self.send(vec![Item::SnapshotRequired]).await?;
                return Ok(None);
            }
        }
        let snapshot = self.service.reader.subscriber_snapshot(self.trims).await?;
        let sequence = snapshot.sequence();
        self.queue.lock().subagents = snapshot.subagent_ids;
        let unsettled = identified::to_confirm(&snapshot.body, &snapshot.resolved_roots);
        let confirm = (!unsettled.is_empty()).then(|| Item::Identities {
            snapshot: identified::frame(&snapshot.body, &unsettled),
            roots: unsettled,
        });
        let mut items = vec![Item::Snapshot(snapshot.body)];
        items.extend(confirm);
        items.extend(marker(None));
        self.send(items).await?;
        Ok(Some(sequence))
    }

    async fn run(
        &mut self,
        input: OrchestrationV2SubscribeShellInput,
        run: Option<String>,
    ) -> Result<(), RpcError> {
        let failed = |message: &str, error: ReadError| {
            tracing::warn!(%error, "{message}");
            snapshot_error(message)
        };
        let after = match self.start(&input, run.as_deref()).await {
            Ok(Some(after)) => after,
            Ok(None) | Err(Ended::Gone) => return Ok(()),
            Err(Ended::Failed(error)) => {
                return Err(failed(
                    "Failed to prepare the application shell stream",
                    error,
                ));
            }
        };
        match self.follow(after).await {
            Ok(()) | Err(Ended::Gone) => Ok(()),
            Err(Ended::Failed(error)) => Err(failed(
                "Failed while streaming the application shell",
                error,
            )),
        }
    }
}

type Feed = Result<Change, ReadError>;

#[async_trait]
impl Streaming for SubscribeShell {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let unreadable = |error: serde_json::Error| RpcError::Die(error.to_string());
        // Newer than the pin, so the generated type does not have it.
        let run = request
            .payload
            .get("eventLogId")
            .filter(|run| !run.is_null());
        let run = run.map(String::deserialize).transpose();
        let run = run.map_err(unreadable)?;
        let input: OrchestrationV2SubscribeShellInput =
            serde_json::from_value(request.payload).map_err(unreadable)?;
        let trims = Trims {
            idle_subagents: input.omit_idle_subagents == Some(true),
            older_settled: input.omit_older_settled == Some(true),
        };
        let form = Form {
            compact_shell: input.compact_shell == Some(true),
            compact_ids: input.compact_ids == Some(true),
        };
        let deltas = input.accept_shell_deltas == Some(true);
        let resolutions = match &self.reader.projects {
            Some(projects) => projects.resolutions(),
            None => stream::pending().boxed(),
        };
        let mut subscriber = Subscriber {
            resolutions,
            service: self,
            sink,
            view: View::new(form, deltas, trims.any()),
            trims,
            queue: Arc::default(),
        };
        tokio::select! {
            () = request.cancelled.cancelled() => Ok(()),
            result = subscriber.run(input, run) => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_changes_go_first() {
        let mut pending = Pending::default();
        let change = |sequence| ThreadChange {
            sequence,
            acknowledges: false,
        };
        // Every second one is a project's.
        for sequence in 1..=1_200 {
            let id = sequence.to_string();
            if sequence % 2 == 0 {
                let project = ProjectChange {
                    sequence,
                    project_id: id.clone(),
                    project: None,
                };
                pending.batch.projects.insert(id, project);
            } else {
                pending.batch.threads.insert(id, change(sequence));
            }
        }
        // Changed again: it is among the newest now.
        pending.batch.threads.insert("1".to_owned(), change(1_201));
        let mut taken = Vec::new();
        for expected in [512, 512, 176] {
            let batch = pending.take();
            let threads = batch.threads.values().map(|it| it.sequence);
            let mut chunk: Vec<i64> = threads
                .chain(batch.projects.values().map(|it| it.sequence))
                .collect();
            chunk.sort_unstable();
            assert_eq!(chunk.len(), expected);
            taken.extend(chunk);
        }
        assert_eq!(taken, (2..=1_201).collect::<Vec<i64>>());
        assert_eq!(pending.batch.len(), 0);
    }
}
