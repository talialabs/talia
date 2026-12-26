//! Follows the threads and tells the phones: T3's `AgentAwarenessRelay.ts`,
//! without a service that is told how each thread stands.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_app::{Need, Want};
use talia_contracts::OrchestrationV2ThreadHistoryOrigin as HistoryOrigin;
use talia_kernel::{Cause, ThreadShells, cause};
use talia_model::{
    Event, EventBody, ProjectId, RunId, RunStatus, StoredEvent, ThreadId, ThreadShell, TurnItem,
};
use talia_prims::DateTimeUtc;
use talia_rules::turn_item_update_can_end_background_work as can_end_background_work;
use talia_rules::{TurnItemFields as _, is_listed_thread_lineage};
use talia_store::Store;
use talia_store::rusqlite::{Connection, OptionalExtension as _};
use tokio::sync::Notify;

use crate::awareness::{Phase, View, Wait, child_wait};
use crate::decide::{Course, FRESH, News};
use crate::desk::{Desk, unkept};
use crate::notice::{Kind, Notice};

/// Several events of one moment are one look.
const TOGETHER: Duration = Duration::from_millis(500);
const MINUTE: i64 = 60 * 1000;
/// When something could not be read.
const AGAIN: i64 = 30 * 1000;
/// What ended so long before the start may not have been told any more.
const BEFORE_START: i64 = 2 * MINUTE;
/// So long it is known what was told of a thread that waits for nobody.
const KNOWN: i64 = 24 * 60 * MINUTE;

/// The threads that may have something to tell: those that wait for the person,
/// and those that ended since `?1`.
const CANDIDATES: &str = "
SELECT thread_id FROM orchestration_v2_projection_runtime_requests WHERE status = 'pending'
UNION
SELECT thread_id
  FROM orchestration_v2_projection_turn_items
       INDEXED BY orchestration_v2_projection_turn_items_active_run_idx
 WHERE status IN ('pending', 'running', 'waiting')
   AND type = 'secret_request' AND status = 'waiting'
UNION
SELECT thread_id
  FROM orchestration_v2_projection_turn_items
       INDEXED BY orchestration_v2_projection_turn_items_waiting_link_idx
 WHERE type = 'link_request' AND status = 'waiting'
UNION
SELECT thread_id
  FROM orchestration_v2_projection_provider_threads
       INDEXED BY orchestration_v2_projection_provider_threads_pending_tasks_idx
 WHERE CASE WHEN json_valid(payload_json)
         THEN json_array_length(payload_json, '$.pendingBackgroundTasks') > 0
         ELSE 0 END
   AND thread_id IS NOT NULL
UNION
SELECT thread_id FROM orchestration_v2_projection_runs WHERE completed_at > ?1";

const PROJECT: &str =
    "SELECT title FROM projection_projects WHERE project_id = ?1 AND deleted_at IS NULL";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the events say, until the worker looks.
#[derive(Default)]
struct Heard {
    dirty: BTreeSet<ThreadId>,
    running: HashMap<ThreadId, RunId>,
}

impl Heard {
    /// Whether `item` belongs to the running turn: a tool that ends while its
    /// run goes on ends nothing in the background, and the run's own change asks
    /// for a look anyway (`foregroundWork.ts`).
    fn is_foreground(&self, thread: &ThreadId, item: &TurnItem) -> bool {
        let run = item.run_id();
        run.is_some_and(|run| self.running.get(thread) == Some(run))
    }

    fn hears(&mut self, event: &Event) -> bool {
        let thread = &event.thread_id;
        match &event.body {
            EventBody::RunCreated(run) | EventBody::RunUpdated(run) => {
                if run.status == RunStatus::Running {
                    self.running.insert(thread.clone(), run.id.clone());
                } else if self.running.get(thread) == Some(&run.id) {
                    self.running.remove(thread);
                }
            }
            EventBody::ThreadDeleted(_) | EventBody::ThreadArchived(_) => {
                self.running.remove(thread);
            }
            EventBody::TurnItemUpdated(item)
                if can_end_background_work(item) && self.is_foreground(thread, item) =>
            {
                return false;
            }
            _ => {}
        }
        self.dirty.insert(thread.clone());
        true
    }
}

pub(crate) struct Watch {
    pub desk: Arc<Desk>,
    pub shells: Want<dyn ThreadShells>,
    pub store: Need<Store>,
    heard: Mutex<Heard>,
    news: Notify,
}

/// `isAgentAwarenessEvent`: the event may change how a thread stands.
fn matters(event: &Event) -> bool {
    match &event.body {
        EventBody::ThreadCreated(thread) => {
            thread.history_origin != Some(Some(HistoryOrigin::V1Import))
        }
        EventBody::ThreadArchived(_)
        | EventBody::ThreadUnarchived(_)
        | EventBody::ThreadDeleted(_)
        | EventBody::ThreadMetadataUpdated(_)
        | EventBody::ThreadPullRequestLinkUpdated(_)
        | EventBody::ThreadPullRequestSynced(_)
        | EventBody::ThreadIssueSynced(_)
        | EventBody::ThreadSettled(_)
        | EventBody::ThreadModelSelectionUpdated(_)
        | EventBody::ThreadProviderSwitched(_)
        | EventBody::RunCreated(_)
        | EventBody::RunUpdated(_)
        | EventBody::RuntimeRequestUpdated(_)
        | EventBody::SubagentUpdated(_)
        | EventBody::ProviderThreadUpdated(_) => true,
        EventBody::TurnItemUpdated(item) => {
            let is_card = matches!(
                **item,
                TurnItem::SecretRequest(_) | TurnItem::LinkRequest(_) | TurnItem::UserMessage(_)
            );
            is_card || can_end_background_work(item)
        }
        _ => false,
    }
}

/// What the worker knows, from the first phone on until the last one goes.
#[derive(Default)]
struct Known {
    /// Of which phones: a new beginning forgets the rest.
    begun: Option<i64>,
    /// What ended before then is not news.
    since: i64,
    /// Whether all threads were looked at once.
    has_looked: bool,
    courses: HashMap<ThreadId, Course>,
    /// The threads to look at again, and when.
    again: BTreeMap<ThreadId, i64>,
    /// The threads that wait for the person below another one, and which.
    children: HashMap<ThreadId, ThreadId>,
    /// How a thread stood when its last notice came up.
    told: HashMap<ThreadId, Standing>,
}

impl Known {
    /// These could not be read.
    fn ask_again(&mut self, threads: BTreeSet<ThreadId>, now: i64) {
        for thread in threads {
            let course = self.courses.entry(thread.clone()).or_default();
            course.is_asked_again(now);
            self.again.insert(thread, now + AGAIN);
        }
    }
}

/// A notice holds for as long as this stays the same.
type Standing = (Option<Phase>, Option<String>, bool);

fn standing(view: &View) -> Standing {
    (view.phase, view.id.clone(), view.finished_and_settled)
}

impl Watch {
    pub(crate) fn new(desk: Arc<Desk>, shells: Want<dyn ThreadShells>, store: Need<Store>) -> Self {
        Self {
            desk,
            shells,
            store,
            heard: Mutex::default(),
            news: Notify::new(),
        }
    }

    /// Asked for each event of the server.
    pub(crate) fn wants(&self, event: &StoredEvent) -> bool {
        self.desk.book.has_phones() && matters(&event.event)
    }

    pub(crate) fn hears(&self, event: &StoredEvent) {
        if lock(&self.heard).hears(&event.event) {
            self.news.notify_one();
        }
    }

    fn now(&self) -> i64 {
        self.desk.clock.now_millis()
    }

    /// Until the server stops.
    pub(crate) async fn work(&self) {
        let started = self.now();
        let mut known = Known::default();
        let mut sweeps_at = started;
        loop {
            let now = self.now();
            if now >= sweeps_at {
                sweeps_at = now + MINUTE;
                self.desk.sweep().await;
                self.prune(&known).await;
            }
            self.look(&mut known, started).await;
            let next = known.again.values().copied().chain([sweeps_at]).min();
            let wait = next.map_or(MINUTE, |next| (next - self.now()).clamp(0, MINUTE));
            let wait = Duration::from_millis(u64::try_from(wait).unwrap_or_default());
            tokio::select! {
                () = self.desk.clock.sleep(wait) => {}
                () = self.desk.begun.notified() => {}
                () = self.news.notified() => self.desk.clock.sleep(TOGETHER).await,
            }
        }
    }

    async fn prune(&self, known: &Known) {
        let then = self.now() - KNOWN;
        let waits = |thread: &str| {
            let mut waits = known
                .courses
                .iter()
                .filter(|(_, course)| course.wait().is_some());
            waits.any(|(id, _)| id.as_str() == thread)
        };
        // Before the first look nobody knows who waits.
        if known.has_looked {
            let pruned = self.desk.book.change(|kept| kept.prune(then, waits)).await;
            let _ = pruned.inspect_err(unkept);
        }
    }

    async fn look(&self, known: &mut Known, started: i64) {
        let begun = self
            .desk
            .book
            .read(|kept| (!kept.phones.is_empty()).then_some(kept.begun));
        let dirty = std::mem::take(&mut lock(&self.heard).dirty);
        let Some(begun) = begun else {
            *known = Known::default();
            return;
        };
        if known.begun != Some(begun) {
            *known = Known {
                begun: Some(begun),
                since: begun.max(started - BEFORE_START),
                ..Known::default()
            };
        }
        let now = self.now();
        let mut threads = dirty;
        let due = known.again.iter().filter(|(_, at)| **at <= now);
        threads.extend(due.map(|(thread, _)| thread.clone()));
        if !known.has_looked {
            match self.candidates(known.since).await {
                Ok(found) => threads.extend(found),
                Err(error) => {
                    tracing::warn!(%error, "could not look up which threads wait");
                    known.ask_again(threads, now);
                    return;
                }
            }
        }
        if !threads.is_empty()
            && let Err(error) = self.look_at(known, &threads).await
        {
            tracing::warn!(%error, "could not read how threads stand");
            known.ask_again(threads, now);
            return;
        }
        if !known.has_looked {
            known.has_looked = true;
            let looked = self.desk.book.change(|kept| kept.looked = true).await;
            let _ = looked.inspect_err(unkept);
        }
    }

    async fn candidates(&self, since: i64) -> talia_store::Result<Vec<ThreadId>> {
        let since = DateTimeUtc::from_millis(since).map(DateTimeUtc::format_iso);
        let since = since.unwrap_or_default();
        let found = self.store.get().read(move |conn: &Connection| {
            let mut statement = conn.prepare_cached(CANDIDATES)?;
            let rows = statement.query_map([since], |row| row.get::<_, String>(0))?;
            let ids = rows.collect::<Result<Vec<_>, _>>()?;
            Ok::<_, talia_store::Error>(ids)
        });
        let found = found.await?;
        Ok(found
            .into_iter()
            .filter_map(|id| ThreadId::new(id).ok())
            .collect())
    }

    async fn project(&self, id: &ProjectId) -> talia_store::Result<Option<String>> {
        let id = id.as_str().to_owned();
        let title = self.store.get().read(move |conn: &Connection| {
            let title = conn.query_row(PROJECT, [id], |row| row.get(0)).optional()?;
            Ok::<_, talia_store::Error>(title)
        });
        title.await
    }

    async fn shells(&self, ids: Vec<ThreadId>) -> Result<HashMap<ThreadId, ThreadShell>, Cause> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let shells = self.shells.get().ok_or_else(|| cause("no thread rows"))?;
        let found = shells.thread_shells(&ids).await?;
        Ok(found
            .into_iter()
            .map(|shell| (shell.id.clone(), shell))
            .collect())
    }

    async fn look_at(&self, known: &mut Known, threads: &BTreeSet<ThreadId>) -> Result<(), Cause> {
        let mut found = self.shells(threads.iter().cloned().collect()).await?;
        // Whoever has to be looked at once more says so below.
        for thread in threads {
            known.again.remove(thread);
        }
        let mut tops = BTreeSet::new();
        for thread in threads {
            let shell = found.get(thread);
            let top = self.top_of(known, thread, shell).await?;
            tops.extend(top);
            if shell.is_none_or(|shell| is_listed_thread_lineage(&shell.lineage)) {
                tops.insert(thread.clone());
            } else {
                known.courses.remove(thread);
            }
        }
        // Those above that were not asked for, and all that waits below one: a
        // child may have changed since it was noted.
        let missing = tops.iter().filter(|id| !threads.contains(*id)).cloned();
        let children = known.children.iter();
        let children = children.filter(|(id, top)| tops.contains(*top) && !threads.contains(*id));
        let missing = missing.chain(children.map(|(id, _)| id.clone())).collect();
        found.extend(self.shells(missing).await?);
        for top in tops {
            known.again.remove(&top);
            let child = newest_child(known, &found, &top);
            let shell = found
                .get(&top)
                .filter(|it| is_listed_thread_lineage(&it.lineage));
            self.follow(known, &top, shell, child.as_ref()).await;
        }
        Ok(())
    }

    /// Notes whether a thread below another one waits, and gives the one above
    /// when that has to be looked at for it.
    async fn top_of(
        &self,
        known: &mut Known,
        thread: &ThreadId,
        shell: Option<&ThreadShell>,
    ) -> Result<Option<ThreadId>, Cause> {
        let Some(shell) = shell.filter(|shell| child_wait(shell).is_some()) else {
            return Ok(known.children.remove(thread));
        };
        if let Some(top) = known.children.get(thread) {
            return Ok(Some(top.clone()));
        }
        let mut seen = HashSet::from([thread.clone()]);
        let mut above = shell.lineage.parent_thread_id.clone();
        while let Some(id) = above {
            if !seen.insert(id.clone()) {
                return Ok(None);
            }
            let Some(shell) = self.shells(vec![id.clone()]).await?.remove(&id) else {
                return Ok(None);
            };
            if !is_below(&shell) {
                known.children.insert(thread.clone(), id.clone());
                return Ok(Some(id));
            }
            above = shell.lineage.parent_thread_id;
        }
        Ok(None)
    }

    async fn follow(
        &self,
        known: &mut Known,
        thread: &ThreadId,
        shell: Option<&ThreadShell>,
        child: Option<&Wait>,
    ) {
        let now = self.now();
        let view = shell
            .map(|shell| View::of(shell, child))
            .unwrap_or_default();
        let stands = standing(&view);
        if known.told.get(thread).is_some_and(|told| *told != stands) {
            // It was answered, went on, or is gone: no later try says it.
            known.told.remove(thread);
            self.desk.overtake(thread.as_str());
        }
        let mut before = known.courses.get(thread).cloned().unwrap_or_default();
        let mut course = before.clone();
        let step = course.look(&view, now, known.since);
        if let (Some(news), Some(shell)) = (&step.news, shell) {
            if !self.tell(shell, news).await {
                // As if it had not been looked at.
                before.is_asked_again(now);
                known.courses.insert(thread.clone(), before);
                known.again.insert(thread.clone(), now + AGAIN);
                return;
            }
            known.told.insert(thread.clone(), stands);
        }
        self.forget_nameless(thread, course.wait().as_ref()).await;
        if let Some(at) = step.again_at {
            known.again.insert(thread.clone(), at);
        }
        if course.is_over() {
            known.courses.remove(thread);
        } else {
            known.courses.insert(thread.clone(), course);
        }
    }

    /// A wait without an id was told once. When it is over, the next one like it
    /// is another one.
    async fn forget_nameless(&self, thread: &ThreadId, waits: Option<&News>) {
        let thread = thread.as_str();
        let stays =
            |name: &str| !News::is_nameless(name) || waits.is_some_and(|news| news.name == name);
        if self.desk.book.read(|kept| kept.stays(thread, stays)) {
            return;
        }
        let forgotten = self.desk.book.change(|kept| kept.untell(thread, stays));
        let _ = forgotten.await.inspect_err(unkept);
    }

    /// False when it could not be done and is to be tried again.
    async fn tell(&self, shell: &ThreadShell, news: &News) -> bool {
        let Some(kind) = Kind::of(news.phase) else {
            return true;
        };
        let project = match self.project(&shell.project_id).await {
            Ok(project) => project,
            Err(error) => {
                tracing::warn!(%error, "no notice: the project could not be read");
                return false;
            }
        };
        // Whoever was revoked a moment ago does not hear of it any more.
        if !self.desk.sweep().await {
            return false;
        }
        let thread = shell.id.as_str();
        let now = self.now();
        // Kept before it is sent: rather none than two.
        let mut is_new = false;
        let told = self.desk.book.change(|kept| {
            // What waited already when notices were turned on is not news.
            let was_there = !kept.looked && news.phase.is_wait();
            let any = !kept.phones.is_empty();
            is_new = any && kept.tell(thread, &news.name, now) && !was_there;
        });
        let _ = told.await.inspect_err(unkept);
        if is_new && let Some(project) = project {
            let ended = shell.updated_at.epoch_millis();
            let until = news.phase.is_end().then_some(ended + FRESH);
            let notice = Notice::of(thread, kind, until, &shell.title, &project);
            self.desk.announce(&notice);
        }
        true
    }
}

/// `findTopLevelThreadId` goes on above such a thread.
fn is_below(shell: &ThreadShell) -> bool {
    use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
    shell.lineage.relationship_to_parent == Some(Relationship::Subagent)
        || shell.lineage.side_chat == Some(Some(true))
}

/// `currentSubagentRequestFor`: the newest wait is the one to tell.
fn newest_child(
    known: &mut Known,
    found: &HashMap<ThreadId, ThreadShell>,
    top: &ThreadId,
) -> Option<Wait> {
    let mut newest = None;
    known.children.retain(|id, above| {
        if above != top {
            return true;
        }
        let shell = found.get(id);
        let Some((shell, wait)) = shell.and_then(|shell| Some((shell, child_wait(shell)?))) else {
            return false;
        };
        let at = shell.updated_at.epoch_millis();
        if newest.as_ref().is_none_or(|(newest, _)| at > *newest) {
            newest = Some((at, wait));
        }
        true
    });
    newest.map(|(_, wait)| wait)
}
