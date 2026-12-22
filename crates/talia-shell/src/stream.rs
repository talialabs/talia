//! `orchestration.subscribeShell` (`ws.ts` `subscribeOrchestrationV2Shell`):
//! a snapshot, or the changes since the client's cursor, `synchronized`, then
//! the rows of whatever changes.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt as _};
use serde_json::json;
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed, Streaming};
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2SubscribeShellInput,
};
use talia_kernel::{EventFilter, EventSink, Subscription};
use talia_model::{EventBody, StoredEvent, TurnItem};
use tokio::time::Instant;

use crate::identified;
use crate::read::{self, Select};
use crate::view::{Item, View};
use crate::{Form, ProjectChange, ReadError, Shell, ShellReader, Trims, trim};

/// A cursor further behind than this gets a snapshot.
const RESUME_MAX_GAP: i64 = 1_000;
const BATCH_SIZE: usize = 512;
/// How long a batch waits for more changes to the same rows.
const BATCH_WINDOW: Duration = Duration::from_millis(50);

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

impl Change {
    fn project(change: ProjectChange) -> Self {
        Self::Project(Box::new(change))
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

/// The project events of a replayed range, each with the project as it is
/// now.
async fn project_changes(
    reader: &ShellReader,
    after: i64,
    through: i64,
) -> Result<Vec<Change>, ReadError> {
    let Some(projects) = &reader.projects else {
        return Ok(Vec::new());
    };
    let events = reader
        .store
        .read(move |conn| read::project_events(conn, after, through))
        .await?;
    if events.is_empty() {
        return Ok(Vec::new());
    }
    let listed = projects.list().await.map_err(ReadError::Projects)?;
    Ok(events
        .into_iter()
        .map(|(sequence, project_id)| {
            let project = listed.iter().find(|p| p.id.as_str() == project_id);
            Change::project(ProjectChange {
                sequence,
                project: project.cloned(),
                project_id,
            })
        })
        .collect())
}

struct Subscriber<'a> {
    service: &'a SubscribeShell,
    sink: &'a mut dyn RpcSink,
    view: View,
    trims: Trims,
    subagents: HashSet<String>,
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
                self.subagents = fresh.subagent_ids;
                written.extend(self.view.write(Item::Snapshot(fresh.body), now));
            }
            written.extend(self.view.write(item, now));
        }
        if !written.is_empty() {
            self.sink.send(written).await?;
        }
        Ok(())
    }

    /// One row per thread and project that changed, in the order of their
    /// latest change.
    async fn items(&mut self, changes: Vec<Change>) -> Result<Vec<Item>, ReadError> {
        let mut threads: BTreeMap<String, (i64, bool)> = BTreeMap::new();
        let mut projects: BTreeMap<String, ProjectChange> = BTreeMap::new();
        let mut identified: Vec<String> = Vec::new();
        for change in changes {
            match change {
                Change::Thread(stored) => {
                    if !publishes(&stored, &mut self.subagents) {
                        continue;
                    }
                    let entry = threads
                        .entry(stored.event.thread_id.as_str().to_owned())
                        .or_default();
                    entry.0 = entry.0.max(stored.sequence);
                    entry.1 |= ACKNOWLEDGED.contains(&stored.event.body.kind());
                }
                Change::Project(change) => {
                    projects.insert(change.project_id.clone(), *change);
                }
                Change::Identified(root) => {
                    if !identified.contains(&root) {
                        identified.push(root);
                    }
                }
            }
        }
        let mut items: Vec<(i64, Item)> = Vec::new();
        for change in projects.into_values() {
            let sequence = change.sequence;
            let item = match change.project {
                Some(project) => Item::ProjectUpdated {
                    sequence,
                    project: serde_json::to_value(project)?,
                },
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
            for (thread_id, (sequence, acknowledges)) in threads {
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

    fn subscribe(&self, after: i64, through: Option<i64>) -> BoxStream<'static, Feed> {
        let subscription = Subscription {
            after_sequence: after,
            through_sequence: through,
            filter: EventFilter::All,
            bounded: true,
            ..Subscription::default()
        };
        self.service
            .events
            .subscribe(subscription)
            .map(|event| event.map(Change::Thread).map_err(ReadError::Events))
            .boxed()
    }

    /// The changes in `(after, through]`, for a client that holds the rows of
    /// `after`. `None` when some of them were deleted meanwhile.
    async fn replay(&mut self, after: i64, through: i64) -> Result<Option<Vec<Item>>, ReadError> {
        let index = self.service.reader.store.read(trim::index).await?;
        self.subagents = trim::Facts::of(&index).subagent_ids;
        let mut changes = Vec::new();
        if after < through {
            let mut events = self.subscribe(after, Some(through));
            while let Some(change) = events.next().await {
                changes.push(change?);
            }
            changes.extend(project_changes(&self.service.reader, after, through).await?);
            // The log says how far it deletes before it does.
            let store = &self.service.reader.store;
            if after < store.read(read::pruned_through).await? {
                return Ok(None);
            }
        }
        self.items(changes).await.map(Some)
    }

    /// Every change after `after`, a batch at a time.
    async fn follow(&mut self, after: i64) -> Result<(), Ended> {
        let projects = match &self.service.reader.projects {
            Some(projects) => projects
                .changes(after)
                .map(|change| change.map(Change::project).map_err(ReadError::Projects))
                .boxed(),
            None => stream::pending().boxed(),
        };
        let resolutions = std::mem::replace(&mut self.resolutions, stream::pending().boxed());
        let resolutions = resolutions.map(|root| Ok(Change::Identified(root)));
        let mut changes = stream::select(
            stream::select(self.subscribe(after, None), projects),
            resolutions,
        );
        while let Some(first) = changes.next().await {
            let mut batch = vec![first?];
            let deadline = Instant::now() + BATCH_WINDOW;
            while batch.len() < BATCH_SIZE {
                match tokio::time::timeout_at(deadline, changes.next()).await {
                    Ok(Some(change)) => batch.push(change?),
                    Ok(None) | Err(_) => break,
                }
            }
            let items = self.items(batch).await?;
            self.send(items).await?;
        }
        Ok(())
    }

    /// The first chunk, and where the live changes start. `None` once the
    /// stream is over.
    async fn start(
        &mut self,
        input: &OrchestrationV2SubscribeShellInput,
    ) -> Result<Option<i64>, Ended> {
        let marker = input.request_completion_marker == Some(true);
        if let Some(after) = input.after_sequence {
            let after = i64::try_from(after).unwrap_or(i64::MAX);
            let head = self
                .service
                .reader
                .store
                .read(read::latest_sequence)
                .await?;
            let pruned = { &self.service.reader.store }.read(read::pruned_through);
            let pruned = pruned.await?;
            // At the head nothing was missed, also when all before it is gone.
            let resumes = after == head
                || (0..=RESUME_MAX_GAP).contains(&head.saturating_sub(after)) && after >= pruned;
            if resumes {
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
                if let Some(replayed) = self.replay(after, head).await? {
                    items.extend(replayed);
                    items.extend(marker.then_some(Item::Synchronized(Some(head))));
                    self.send(items).await?;
                    return Ok(Some(head));
                }
            }
            if input.http_snapshot_fallback.is_some() {
                self.send(vec![Item::SnapshotRequired]).await?;
                return Ok(None);
            }
        }
        let snapshot = self.service.reader.subscriber_snapshot(self.trims).await?;
        let sequence = snapshot.sequence();
        self.subagents = snapshot.subagent_ids;
        let unsettled = identified::to_confirm(&snapshot.body, &snapshot.resolved_roots);
        let confirm = (!unsettled.is_empty()).then(|| Item::Identities {
            snapshot: identified::frame(&snapshot.body, &unsettled),
            roots: unsettled,
        });
        let mut items = vec![Item::Snapshot(snapshot.body)];
        items.extend(confirm);
        items.extend(marker.then_some(Item::Synchronized(None)));
        self.send(items).await?;
        Ok(Some(sequence))
    }

    async fn run(&mut self, input: OrchestrationV2SubscribeShellInput) -> Result<(), RpcError> {
        let failed = |message: &str, error: ReadError| {
            tracing::warn!(%error, "{message}");
            snapshot_error(message)
        };
        let after = match self.start(&input).await {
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
        let input: OrchestrationV2SubscribeShellInput = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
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
            subagents: HashSet::new(),
        };
        tokio::select! {
            () = request.cancelled.cancelled() => Ok(()),
            result = subscriber.run(input) => result,
        }
    }
}
