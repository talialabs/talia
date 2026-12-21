//! What a release writes: the end of the session, of the questions it still
//! asked, and of the work its process took with it
//! (`ProviderSessionManager.ts:1151-1770`).

use std::collections::HashSet;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use talia_contracts::{
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2ProviderSessionStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus, OrchestrationV2RuntimeRequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherRequest,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestResponseCapabilityNotResumable as NotResumable,
    OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2SubagentOrigin,
    OrchestrationV2SubagentStatus as SubagentStatus, OrchestrationV2TurnItemSubagentOrigin, lit,
};
use talia_kernel::*;
use talia_model::*;

use crate::items::{ItemStatus, NodeStatus, ended, head, is_active, node_is_active};
use crate::manager::{Inner, Live};
use crate::work::{self, RosterTask, Work};

const OPEN: &[&str] = &["pending", "running", "waiting"];
const LOST: &[&str] = &["interrupted", "failed", "cancelled"];
/// Tool calls that only a live process can end.
const TOOL_CALLS: &[&str] = &["command_execution", "dynamic_tool"];
const LOST_WORK: &[&str] = &["command_execution", "dynamic_tool", "subagent"];

/// How often a write is tried again when the record changed in between.
const PASSES: usize = 3;

/// Everything the records of one release depend on.
pub(crate) struct Released {
    pub live: Arc<Live>,
    pub attached: IndexSet<ThreadId>,
    pub last_detached: Option<ThreadId>,
    /// The thread whose detach ended the session.
    pub detached: Option<ThreadId>,
    pub reason: ReleaseReason,
    pub detail: Option<String>,
    pub at: Timestamp,
    pub provider_threads: Vec<ReleasedThread>,
}

/// A provider thread of the session, read before a replacement or the run that
/// used it can change it.
#[derive(Clone)]
pub(crate) struct ReleasedThread {
    pub thread_id: ThreadId,
    pub provider_thread_id: ProviderThreadId,
    pub driver: ProviderDriverKind,
    task_ids: HashSet<String>,
    lost_tasks: Vec<RosterTask>,
    lost_items: HashSet<TurnItemId>,
}

impl Released {
    fn failed(&self) -> bool {
        self.reason == ReleaseReason::RuntimeError
    }

    /// A detach removes its thread before the release, whose records still
    /// belong to it.
    fn threads(&self) -> IndexSet<ThreadId> {
        let mut threads = self.attached.clone();
        threads.extend(self.detached.clone());
        threads
    }
}

/// The first error of steps that all have to run.
#[derive(Default)]
struct First(Option<Cause>);

impl First {
    fn note(&mut self, result: Result<(), Cause>) {
        if let Err(error) = result {
            self.0.get_or_insert(error);
        }
    }
}

fn item_kind(item: &TurnItem) -> Option<&'static str> {
    match item {
        TurnItem::CommandExecution(_) => Some("command_execution"),
        TurnItem::DynamicTool(_) => Some("dynamic_tool"),
        TurnItem::Subagent(_) => Some("subagent"),
        _ => None,
    }
}

fn is_native_subagent(item: &TurnItem) -> Option<bool> {
    match item {
        TurnItem::Subagent(item) => {
            Some(item.origin == OrchestrationV2TurnItemSubagentOrigin::ProviderNative)
        }
        _ => None,
    }
}

fn subagent_is_active(status: SubagentStatus) -> bool {
    use SubagentStatus::{Pending, Running, Waiting};
    matches!(status, Pending | Running | Waiting)
}

fn turn_is_active(status: TurnStatus) -> bool {
    matches!(status, TurnStatus::Pending | TurnStatus::Running)
}

impl Inner {
    pub(crate) async fn records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, Cause> {
        let reads = self.deps.reads.get();
        let records = reads.thread_records(thread_id, fields, filter).await;
        records.map_err(cause)
    }

    pub(crate) async fn write(&self, write: Write) -> Result<Written, Cause> {
        self.deps.sink.get().write(write).await.map_err(cause)
    }

    /// Empty when nothing died with the process, or when the read failed: the
    /// release itself must go on.
    pub(crate) async fn released_threads(
        &self,
        live: &Live,
        threads: &IndexSet<ThreadId>,
        reason: ReleaseReason,
    ) -> Vec<ReleasedThread> {
        if reason == ReleaseReason::ServerShutdown
            || !live.runtime.features().background_tasks_end_with_process
        {
            return Vec::new();
        }
        let read = self.read_released_threads(live, threads, reason).await;
        read.unwrap_or_else(|error| {
            tracing::warn!(session = %live.id, %error, "could not read the threads of a released session");
            Vec::new()
        })
    }

    async fn read_released_threads(
        &self,
        live: &Live,
        threads: &IndexSet<ThreadId>,
        reason: ReleaseReason,
    ) -> Result<Vec<ReleasedThread>, Cause> {
        let failed = reason == ReleaseReason::RuntimeError;
        let mut released = Vec::new();
        for thread_id in threads {
            let fields = [RecordField::ProviderThreads];
            let records = self
                .records(thread_id, &fields, RecordFilter::default())
                .await?;
            let mut own = records.provider_threads;
            own.retain(|thread| thread.provider_session_id.as_ref() == Some(&live.id));
            // Read before the runs hear of it: they may end this work first.
            let open = if failed && !own.is_empty() {
                self.open_items(thread_id, LOST_WORK).await?
            } else {
                Vec::new()
            };
            for thread in own {
                let tasks = RosterTask::all(
                    thread
                        .pending_background_tasks
                        .as_ref()
                        .and_then(Option::as_ref),
                );
                let note = failed && thread.owner_node_id.is_none();
                let lost = |item: &&TurnItem| {
                    head(item).provider_thread_id == Some(&thread.id)
                        && is_native_subagent(item) != Some(false)
                };
                released.push(ReleasedThread {
                    thread_id: thread_id.clone(),
                    task_ids: tasks.iter().map(|task| task.task_id.clone()).collect(),
                    lost_items: open
                        .iter()
                        .filter(|_| note)
                        .filter(lost)
                        .map(|item| head(item).id.clone())
                        .collect(),
                    lost_tasks: if note { tasks } else { Vec::new() },
                    provider_thread_id: thread.id,
                    driver: thread.driver,
                });
            }
        }
        Ok(released)
    }

    async fn open_items(
        &self,
        thread_id: &ThreadId,
        types: &[&'static str],
    ) -> Result<Vec<TurnItem>, Cause> {
        let filter = RecordFilter {
            turn_item_types: Some(types.to_vec()),
            turn_item_statuses: Some(OPEN.to_vec()),
            ..Default::default()
        };
        let records = self
            .records(thread_id, &[RecordField::TurnItems], filter)
            .await?;
        let mut items = records.turn_items;
        items.retain(|item| {
            item_kind(item).is_some_and(|kind| types.contains(&kind))
                && is_active(head(item).status)
        });
        Ok(items)
    }

    /// Every part is written even if an earlier one failed.
    pub(crate) async fn write_release(&self, released: &Released) -> Result<(), Cause> {
        let mut first = First::default();
        first.note(self.write_session_end(released).await);
        {
            // Not while the pump is storing a question of this session.
            let _permit = released.live.requests.lock().await;
            first.note(self.write_unanswered_requests(released).await);
        }
        first.note(self.write_lost_work(released).await);
        first.0.map_or(Ok(()), Err)
    }

    async fn write_session_end(&self, released: &Released) -> Result<(), Cause> {
        let live = &released.live;
        let now = self.env().now();
        let mut session = live.runtime.provider_session().clone();
        session.startup_phase = None;
        session.startup_phase_thread_id = None;
        session.status = if released.failed() {
            OrchestrationV2ProviderSessionStatus::Error
        } else {
            OrchestrationV2ProviderSessionStatus::Stopped
        };
        if matches!(session.extension_statuses, Some(Some(_))) {
            session.extension_statuses = Some(Some(Vec::new()));
        }
        session.updated_at = now;
        session.last_error = released.failed().then(|| {
            let detail = released.detail.clone();
            detail.unwrap_or_else(|| "Provider runtime failed.".to_owned())
        });

        // With every thread detached the status still needs one to be stored
        // through; detaching it again keeps clients from showing the session.
        let via = released.last_detached.as_ref();
        let via = via.filter(|_| released.attached.is_empty());
        let updated = EventBody::ProviderSessionUpdated(Box::new(session));
        let mut events: Vec<Event> = released
            .attached
            .iter()
            .chain(via)
            .map(|thread_id| self.session_event(live, thread_id, updated.clone()))
            .collect();
        if let Some(thread_id) = via {
            let detached = EventBody::ProviderSessionDetached(Box::new(ProviderSessionDetached {
                provider_session_id: live.id.clone(),
                detached_at: now,
                reason: Some(Some(
                    "Idle thread unloaded from the shared provider session.".to_owned(),
                )),
            }));
            events.push(self.session_event(live, thread_id, detached));
        }
        if !events.is_empty() {
            // The same id may be open again by now. A stored session has one
            // status, so only the latest process under the id reports its end.
            let write = Write {
                events,
                guard: Guard::OnlyIf(self.is_latest_open(live)),
                ..Default::default()
            };
            self.write(write).await?;
        }
        self.forget_open(live);
        Ok(())
    }

    /// Questions nobody can answer any more.
    async fn write_unanswered_requests(&self, released: &Released) -> Result<(), Cause> {
        let live = &released.live;
        let now = self.env().now();
        let failed = released.failed();
        let status = match released.reason {
            ReleaseReason::ManualShutdown | ReleaseReason::ServerShutdown => {
                RequestStatus::Cancelled
            }
            ReleaseReason::RuntimeError | ReleaseReason::IdleTimeout => RequestStatus::Expired,
        };
        let reason = if failed {
            "Provider session failed before this runtime request was resolved."
        } else {
            "Provider session was closed before this runtime request was resolved."
        };
        let mut events = Vec::new();
        for thread_id in released.threads() {
            let filter = RecordFilter {
                runtime_request_statuses: Some(vec!["pending"]),
                ..Default::default()
            };
            let records = self
                .records(&thread_id, &[RecordField::RuntimeRequests], filter)
                .await?;
            let mut requests = records.runtime_requests;
            requests.retain(|request| {
                let ours = matches!(&request.response_capability,
                    Capability::Live(live_on) if live_on.provider_session_id == live.id);
                // The next start decides which questions survive.
                let survives = released.reason == ReleaseReason::ServerShutdown
                    && request.kind
                        == OrchestrationV2RuntimeRequestKind::Variant1(OtherRequest::UserInput);
                request.status == RequestStatus::Pending
                    && ours
                    && request.created_at <= released.at
                    && !survives
            });
            if requests.is_empty() {
                continue;
            }
            let filter = RecordFilter {
                node_ids: Some(requests.iter().map(|r| r.node_id.clone()).collect()),
                turn_item_request_ids: Some(requests.iter().map(|r| r.id.clone()).collect()),
                turn_item_types: Some(vec!["approval_request", "user_input_request"]),
                ..Default::default()
            };
            let fields = [RecordField::Nodes, RecordField::TurnItems];
            let records = self.records(&thread_id, &fields, filter).await?;
            let mut push = |run: Option<RunId>, node: Option<NodeId>, body: EventBody| {
                let mut draft = EventDraft::new(thread_id.clone(), now, body);
                draft.driver = Some(live.runtime.driver().clone());
                draft.run_id = run;
                draft.node_id = node;
                events.push(draft.with_id(self.env().event_id()));
            };
            for mut request in requests {
                request.status = status;
                request.response_capability = Capability::NotResumable(NotResumable {
                    r#type: lit::NotResumable,
                    reason: reason.to_owned(),
                });
                request.resolved_at = Some(now);
                let node_id = request.node_id.clone();
                let request_id = request.id.clone();
                let updated = EventBody::RuntimeRequestUpdated(Box::new(request));
                push(None, Some(node_id.clone()), updated);

                if let Some(node) = records.nodes.iter().find(|node| node.id == node_id) {
                    let mut node = node.clone();
                    node.status = if failed {
                        NodeStatus::Failed
                    } else {
                        NodeStatus::Cancelled
                    };
                    node.completed_at = Some(now);
                    let run = node.run_id.clone();
                    push(run, Some(node_id), EventBody::NodeUpdated(Box::new(node)));
                }
                let asked = records.turn_items.iter().find(|item| match item {
                    TurnItem::ApprovalRequest(item) => item.request_id == request_id,
                    TurnItem::UserInputRequest(item) => item.request_id == request_id,
                    _ => false,
                });
                if let Some(item) = asked {
                    let status = if failed {
                        ItemStatus::Failed
                    } else {
                        ItemStatus::Cancelled
                    };
                    let (run, node) = (head(item).run_id.cloned(), head(item).node_id.cloned());
                    let item = ended(item.clone(), status, now, now);
                    push(run, node, EventBody::TurnItemUpdated(Box::new(item)));
                }
            }
        }
        if events.is_empty() {
            return Ok(());
        }
        let write = Write {
            events,
            ..Default::default()
        };
        self.write(write).await.map(drop)
    }

    async fn write_lost_work(&self, released: &Released) -> Result<(), Cause> {
        for thread in &released.provider_threads {
            self.write_roster(thread).await?;
            self.write_open_work(thread, released.at).await?;
            let tasks = thread.lost_tasks.iter().filter_map(RosterTask::work);
            let provider_thread = &thread.provider_thread_id;
            let tasks = tasks.map(|work| (provider_thread.clone(), work)).collect();
            self.write_work_note(&thread.thread_id, tasks, &thread.lost_items)
                .await?;
        }
        Ok(())
    }

    /// Tool calls and subagents. Runs again once the runs have stored what was
    /// still queued for them.
    pub(crate) async fn write_open_work(
        &self,
        thread: &ReleasedThread,
        released_at: Timestamp,
    ) -> Result<(), Cause> {
        self.write_tool_calls(thread, released_at).await?;
        self.write_subagents(thread, released_at).await
    }

    /// A dead process cannot say that its tasks ended, and a thread with tasks
    /// on its roster is shown as waiting.
    async fn write_roster(&self, released: &ReleasedThread) -> Result<(), Cause> {
        if released.task_ids.is_empty() {
            return Ok(());
        }
        for _ in 0..PASSES {
            let fields = [RecordField::ProviderThreads];
            let records = self
                .records(&released.thread_id, &fields, RecordFilter::default())
                .await?;
            let mut stored = records.provider_threads.into_iter();
            let Some(stored) = stored.find(|t| t.id == released.provider_thread_id) else {
                return Ok(());
            };
            let mut updated = stored.clone();
            let Some(Some(tasks)) = &mut updated.pending_background_tasks else {
                return Ok(());
            };
            let before = tasks.len();
            tasks.retain(|task| {
                !RosterTask::read(task)
                    .is_some_and(|task| released.task_ids.contains(&task.task_id))
            });
            if tasks.len() == before {
                return Ok(());
            }
            let now = self.env().now();
            updated.updated_at = now;
            let driver = updated.driver.clone();
            let instance = updated.provider_instance_id.clone();
            let body = EventBody::ProviderThreadUpdated(Box::new(updated));
            let mut draft = EventDraft::new(released.thread_id.clone(), now, body);
            draft.driver = Some(driver);
            let write = Write {
                events: vec![draft.instance(instance).with_id(self.env().event_id())],
                guard: Guard::ProviderThreadUnchanged(Box::new(stored)),
                ..Default::default()
            };
            if self.write(write).await?.committed {
                return Ok(());
            }
        }
        tracing::warn!(thread = %released.provider_thread_id, "the task roster of a released session kept changing");
        Ok(())
    }

    /// Items that started later belong to a replacement session.
    async fn cut_off_calls(
        &self,
        released: &ReleasedThread,
        at: Timestamp,
    ) -> Result<Vec<TurnItem>, Cause> {
        let mut items = self.open_items(&released.thread_id, TOOL_CALLS).await?;
        items.retain(|item| {
            let head = head(item);
            head.provider_thread_id == Some(&released.provider_thread_id)
                && head.started_at.unwrap_or(head.updated_at) <= at
        });
        Ok(items)
    }

    async fn write_tool_calls(
        &self,
        released: &ReleasedThread,
        at: Timestamp,
    ) -> Result<(), Cause> {
        let thread_id = &released.thread_id;
        let mut pending = self.cut_off_calls(released, at).await?;
        for _ in 0..PASSES {
            if pending.is_empty() {
                return Ok(());
            }
            let ids = pending
                .iter()
                .filter_map(|item| head(item).node_id.cloned());
            let nodes = self.nodes(thread_id, ids.collect()).await?;
            // One write for each: a completion that was still queued then only
            // refuses the end of its own item.
            for item in pending {
                let now = self.env().now();
                let mut events = Vec::new();
                let mut push = |run: Option<RunId>, node: Option<NodeId>, body| {
                    let mut draft = EventDraft::new(thread_id.clone(), now, body);
                    draft.driver = Some(released.driver.clone());
                    draft.run_id = run;
                    draft.node_id = node;
                    events.push(draft.with_id(self.env().event_id()));
                };
                let (run_id, node_id) = (head(&item).run_id.cloned(), head(&item).node_id.cloned());
                let node = nodes.iter().find(|node| Some(&node.id) == node_id.as_ref());
                if let Some(node) = node.filter(|node| node_is_active(node.status)) {
                    let mut node = node.clone();
                    node.status = NodeStatus::Interrupted;
                    node.completed_at = Some(now);
                    let run = node.run_id.clone();
                    push(
                        run,
                        Some(node.id.clone()),
                        EventBody::NodeUpdated(Box::new(node)),
                    );
                }
                let end = ended(item.clone(), ItemStatus::Interrupted, now, now);
                push(run_id, node_id, EventBody::TurnItemUpdated(Box::new(end)));
                let guard = Guard::TurnItemUnchanged(Box::new(item));
                self.write(Write {
                    events,
                    guard,
                    ..Default::default()
                })
                .await?;
            }
            // Queued events can also store further items that were cut off.
            pending = self.cut_off_calls(released, at).await?;
        }
        if !pending.is_empty() {
            tracing::warn!(thread = %released.provider_thread_id, open = pending.len(), "tool calls of a released session stay open");
        }
        Ok(())
    }

    async fn nodes(&self, thread_id: &ThreadId, ids: Vec<NodeId>) -> Result<Vec<Node>, Cause> {
        let filter = RecordFilter {
            node_ids: Some(ids.clone()),
            ..Default::default()
        };
        let mut nodes = self
            .records(thread_id, &[RecordField::Nodes], filter)
            .await?
            .nodes;
        nodes.retain(|node| ids.contains(&node.id));
        Ok(nodes)
    }

    /// Native subagents that lived in the process, with their items and nodes.
    async fn cut_off_subagents(
        &self,
        released: &ReleasedThread,
        at: Timestamp,
    ) -> Result<(Vec<Subagent>, Vec<TurnItem>, Vec<Node>), Cause> {
        let filter = RecordFilter {
            omit_settled_subagents: SettledSubagents::Omit,
            turn_item_types: Some(vec!["subagent"]),
            turn_item_statuses: Some(OPEN.to_vec()),
            ..Default::default()
        };
        let fields = [RecordField::Subagents, RecordField::TurnItems];
        let records = self.records(&released.thread_id, &fields, filter).await?;
        let mut items = records.turn_items;
        items.retain(|item| matches!(item, TurnItem::Subagent(_)) && is_active(head(item).status));
        let parked = |subagent: &Subagent| subagent.parked.flatten().is_some();
        let mut subagents = records.subagents;
        subagents.retain(|subagent| {
            let since = if parked(subagent) {
                subagent.updated_at
            } else {
                subagent.started_at.unwrap_or(subagent.updated_at)
            };
            // Record and item are written together; one without a live item
            // lost its end.
            let item = item_of(&items, &subagent.id);
            let provider_thread = item.map(|item| head(item).provider_thread_id);
            subagent.origin == OrchestrationV2SubagentOrigin::ProviderNative
                && subagent.driver == released.driver
                && (parked(subagent) || subagent_is_active(subagent.status))
                && since <= at
                && provider_thread.is_none_or(|id| id == Some(&released.provider_thread_id))
        });
        if subagents.is_empty() {
            return Ok((subagents, items, Vec::new()));
        }
        let ids = subagents
            .iter()
            .map(|subagent| subagent.id.clone())
            .collect();
        let nodes = self.nodes(&released.thread_id, ids).await?;
        // The item of a parked worker is settled; its node still names the owner.
        subagents.retain(|subagent| {
            !parked(subagent)
                || nodes.iter().any(|node| {
                    node.id == subagent.id
                        && node.provider_thread_id.as_ref() == Some(&released.provider_thread_id)
                })
        });
        Ok((subagents, items, nodes))
    }

    async fn write_subagents(&self, released: &ReleasedThread, at: Timestamp) -> Result<(), Cause> {
        let (mut subagents, mut items, mut nodes) = self.cut_off_subagents(released, at).await?;
        for _ in 0..PASSES {
            if subagents.is_empty() {
                return Ok(());
            }
            for subagent in subagents {
                let now = self.env().now();
                let node = nodes.iter().find(|node| node.id == subagent.id);
                let item = item_of(&items, &subagent.id);
                let mut events = self.end_subagent(&subagent, node, item, now);
                if subagent.parked.flatten().is_none()
                    && let Some(child) = &subagent.child_thread_id
                {
                    events.extend(self.end_child_turns(child, &subagent, now).await?);
                }
                let guard = Guard::SubagentUnchanged(Box::new(subagent));
                self.write(Write {
                    events,
                    guard,
                    ..Default::default()
                })
                .await?;
            }
            (subagents, items, nodes) = self.cut_off_subagents(released, at).await?;
        }
        if !subagents.is_empty() {
            tracing::warn!(thread = %released.provider_thread_id, open = subagents.len(), "subagents of a released session stay open");
        }
        Ok(())
    }

    /// `endOrphanedNativeSubagent` with status `interrupted`
    /// (`subagentProjection.ts:501-583`).
    fn end_subagent(
        &self,
        subagent: &Subagent,
        node: Option<&Node>,
        item: Option<&TurnItem>,
        now: Timestamp,
    ) -> Vec<Event> {
        let event = |driver: Option<&ProviderDriverKind>, body| {
            let mut draft = EventDraft::new(subagent.thread_id.clone(), now, body);
            draft.run_id = subagent.run_id.clone();
            draft.driver = driver.cloned();
            draft
                .node(subagent.id.clone())
                .instance(subagent.provider_instance_id.clone())
                .with_id(self.env().event_id())
        };
        let mut updated = subagent.clone();
        updated.updated_at = now;
        if subagent.parked.flatten().is_some() && subagent.status == SubagentStatus::Idle {
            // An idle worker is settled; only the session could say it waits.
            updated.parked = None;
            let body = EventBody::SubagentUpdated(Box::new(updated));
            return vec![event(Some(&subagent.driver), body)];
        }
        let mut events = Vec::new();
        if subagent_is_active(subagent.status) {
            updated.status = SubagentStatus::Interrupted;
            updated.completed_at = Some(now);
            let body = EventBody::SubagentUpdated(Box::new(updated));
            events.push(event(Some(&subagent.driver), body));
        }
        if let Some(node) = node.filter(|node| node_is_active(node.status)) {
            let mut node = node.clone();
            node.status = NodeStatus::Interrupted;
            node.completed_at = Some(now);
            events.push(event(None, EventBody::NodeUpdated(Box::new(node))));
        }
        if let Some(item) = item.filter(|item| is_active(head(item).status)) {
            let item = ended(item.clone(), ItemStatus::Interrupted, now, now);
            events.push(event(None, EventBody::TurnItemUpdated(Box::new(item))));
        }
        events
    }

    /// `endRunlessRootTurns` with status `interrupted`
    /// (`subagentProjection.ts:585-690`).
    async fn end_child_turns(
        &self,
        child: &ThreadId,
        subagent: &Subagent,
        now: Timestamp,
    ) -> Result<Vec<Event>, Cause> {
        let filter = RecordFilter {
            turn_item_run_ids: Some(vec![None]),
            turn_item_statuses: Some(OPEN.to_vec()),
            ..Default::default()
        };
        let fields = [
            RecordField::Nodes,
            RecordField::ProviderTurns,
            RecordField::TurnItems,
        ];
        let reads = self.deps.reads.get();
        let records = match reads.thread_records(child, &fields, filter).await {
            Ok(records) => records,
            Err(ReadError::NotFound(_)) => return Ok(Vec::new()),
            Err(error) => return Err(cause(error)),
        };
        let mut events = Vec::new();
        for node in &records.nodes {
            if node.kind != NodeKind::RootTurn
                || node.run_id.is_some()
                || !node_is_active(node.status)
            {
                continue;
            }
            let mut push = |body| {
                let draft = EventDraft::new(child.clone(), now, body)
                    .node(node.id.clone())
                    .instance(subagent.provider_instance_id.clone());
                events.push(draft.with_id(self.env().event_id()));
            };
            let mut end = node.clone();
            end.status = NodeStatus::Interrupted;
            end.completed_at = Some(now);
            push(EventBody::NodeUpdated(Box::new(end)));
            for item in &records.turn_items {
                let of = head(item);
                if of.node_id != Some(&node.id) || of.run_id.is_some() || !is_active(of.status) {
                    continue;
                }
                let mut item = ended(item.clone(), ItemStatus::Interrupted, now, now);
                match &mut item {
                    TurnItem::Reasoning(item) => item.streaming = false,
                    TurnItem::AssistantMessage(item) => item.streaming = false,
                    _ => {}
                }
                push(EventBody::TurnItemUpdated(Box::new(item)));
            }
            for turn in &records.provider_turns {
                if turn.node_id != node.id
                    || turn.run_attempt_id.is_some()
                    || !turn_is_active(turn.status)
                {
                    continue;
                }
                let mut turn = turn.clone();
                turn.status = TurnStatus::Interrupted;
                turn.completed_at = Some(now);
                push(EventBody::ProviderTurnUpdated(Box::new(turn)));
            }
        }
        Ok(events)
    }

    /// Records the lost work on the run that started it and wakes that run, so
    /// that the agent starts it again instead of waiting for it.
    pub(crate) async fn write_work_note(
        &self,
        thread_id: &ThreadId,
        mut lost: Vec<(ProviderThreadId, Work)>,
        lost_items: &HashSet<TurnItemId>,
    ) -> Result<(), Cause> {
        if lost.is_empty() && lost_items.is_empty() {
            return Ok(());
        }
        let filter = RecordFilter {
            turn_item_types: Some(LOST_WORK.to_vec()),
            turn_item_statuses: Some(LOST.to_vec()),
            ..Default::default()
        };
        let fields = [RecordField::Runs, RecordField::TurnItems];
        let records = self.records(thread_id, &fields, filter).await?;
        for item in &records.turn_items {
            // Ended by this release or by the run. One that completed after all
            // is not lost.
            let ended_by_loss = matches!(
                head(item).status,
                ItemStatus::Interrupted | ItemStatus::Failed | ItemStatus::Cancelled
            );
            if !ended_by_loss || !lost_items.contains(head(item).id) {
                continue;
            }
            let thread = work::awaiting_provider_thread(item, &records.runs);
            lost.extend(thread.zip(work::of_item(item)));
        }
        let mut by_run: IndexMap<RunId, (&Run, Vec<Work>)> = IndexMap::new();
        for (provider_thread_id, work) in lost {
            if let Some(run) = work::latest_started_run(&records.runs, &provider_thread_id) {
                let entry = by_run.entry(run.id.clone()).or_insert((run, Vec::new()));
                entry.1.push(work);
            }
        }
        if by_run.is_empty() {
            return Ok(());
        }
        let now = self.env().now();
        let mut write = Write::default();
        for (run_id, (run, work)) in by_run {
            let noted = run.restart_cancelled_background_work.clone().flatten();
            let body =
                EventBody::RunBackgroundWorkCancelled(Box::new(RunBackgroundWorkCancelled {
                    run_id: run_id.clone(),
                    restart_cancelled_background_work: work::merge([
                        noted.unwrap_or_default(),
                        work,
                    ]),
                }));
            let draft = EventDraft::new(thread_id.clone(), now, body)
                .run(run_id.clone())
                .instance(run.provider_instance_id.clone());
            write.events.push(draft.with_id(self.env().event_id()));
            write.effects.push(PendingEffect {
                id: format!("effect:restart-continuation:{run_id}"),
                command_id: CommandId::new(format!("command:provider-exit-continuation:{run_id}"))
                    .map_err(cause)?,
                thread_id: thread_id.clone(),
                request: EffectRequest::RuntimeContinue {
                    source_run_id: run_id,
                    process_loss_count: None,
                    cause: Some("provider_exit".to_owned()),
                },
                available_at: None,
            });
        }
        self.write(write).await.map(drop)
    }
}

fn item_of<'a>(items: &'a [TurnItem], subagent: &NodeId) -> Option<&'a TurnItem> {
    items
        .iter()
        .find(|item| matches!(item, TurnItem::Subagent(item) if item.subagent_id == *subagent))
}
