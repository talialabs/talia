//! A store in memory and a fake agent, for tests of the whole manager.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::{Call, CountingUuids, FakeReads, FakeSession, FakeSink, UpsertOverlay};
use talia_kernel::*;
use talia_model::*;
use talia_prims::ManualClock;
use talia_provider::failure::UserFacing;
use talia_provider::*;
use talia_sessions::{SessionDeps, SessionManager};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

pub use talia_kernel::testing::id;

pub type Failing = fn(&Write) -> bool;

/// Applies what is written to records that the reads answer from.
#[derive(Default)]
pub struct Store {
    pub log: FakeSink,
    records: Mutex<FakeReads>,
    effects: Mutex<Vec<PendingEffect>>,
    failing: Mutex<Option<Failing>>,
    pub failures: AtomicUsize,
}

pub fn locked<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("no test thread panicked")
}

fn item_id(item: &TurnItem) -> Value {
    serde_json::to_value(item).expect("an item is JSON")["id"].clone()
}

impl Store {
    pub fn apply(&self, event: &Event) {
        let mut reads = locked(&self.records);
        if let EventBody::ThreadCreated(thread) = &event.body {
            let records = ThreadRecords::of(thread.as_ref().clone());
            reads.threads.insert(event.thread_id.clone(), records);
            return;
        }
        let Some(records) = reads.threads.get_mut(&event.thread_id) else {
            return;
        };
        match &event.body {
            EventBody::ThreadDeleted(thread) => records.thread = thread.as_ref().clone(),
            EventBody::TurnItemUpdated(item) => {
                let id = item_id(item);
                match records.turn_items.iter_mut().find(|old| item_id(old) == id) {
                    Some(old) => *old = item.as_ref().clone(),
                    None => records.turn_items.push(item.as_ref().clone()),
                }
            }
            EventBody::ProviderSessionDetached(detached) => records
                .provider_sessions
                .retain(|session| session.id != detached.provider_session_id),
            EventBody::RunBackgroundWorkCancelled(noted) => {
                for run in records.runs.iter_mut().filter(|run| run.id == noted.run_id) {
                    run.restart_cancelled_background_work =
                        Some(Some(noted.restart_cancelled_background_work.clone()));
                }
            }
            _ => UpsertOverlay.apply(records, std::slice::from_ref(event)),
        }
    }

    pub fn seed(&self, body: Value) {
        self.apply(&serde_json::from_value(body).expect("an event"));
    }

    pub fn fail_when(&self, failing: Option<Failing>) {
        *locked(&self.failing) = failing;
    }

    pub fn effects(&self) -> Vec<PendingEffect> {
        locked(&self.effects).clone()
    }

    /// `<event type> <record id> <status>` of everything written.
    pub fn written(&self) -> Vec<String> {
        let events = self.log.events();
        let line = |event: &Arc<StoredEvent>| {
            let payload = event.event.body.payload_json().expect("a payload");
            let text = |key: &str| payload[key].as_str().unwrap_or("-").to_owned();
            format!(
                "{} {} {}",
                event.event.body.kind(),
                text("id"),
                text("status")
            )
        };
        events.iter().map(line).collect()
    }

    fn holds(&self, guard: Guard, thread: Option<&ThreadId>) -> bool {
        let reads = locked(&self.records);
        let records = thread.and_then(|thread| reads.threads.get(thread));
        match guard {
            Guard::None => true,
            Guard::OnlyIf(holds) => holds(),
            Guard::ProviderThreadUnchanged(old) => {
                records.is_some_and(|records| records.provider_threads.contains(&old))
            }
            Guard::TurnItemUnchanged(old) => {
                records.is_some_and(|records| records.turn_items.contains(&old))
            }
            Guard::SubagentUnchanged(old) => {
                records.is_some_and(|records| records.subagents.contains(&old))
            }
            Guard::RunCurrent { .. }
            | Guard::ProviderThreadOwner { .. }
            | Guard::NotEndedAfter { .. } => {
                panic!("the sessions do not use this guard")
            }
        }
    }
}

#[async_trait]
impl EventSink for Store {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        self.log.commit_command(commit).await
    }
    async fn commit_rejected(&self, no: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        self.log.commit_rejected(no).await
    }
    async fn write(&self, mut write: Write) -> Result<Written, SinkError> {
        if locked(&self.failing).is_some_and(|failing| failing(&write)) {
            self.failures.fetch_add(1, Ordering::Relaxed);
            return Err(SinkError::Write {
                event_count: write.events.len(),
                cause: None,
            });
        }
        let thread = write.events.first().map(|event| event.thread_id.clone());
        if !self.holds(std::mem::take(&mut write.guard), thread.as_ref()) {
            return Ok(Written::default());
        }
        for event in &write.events {
            self.apply(event);
        }
        locked(&self.effects).append(&mut write.effects);
        self.log.write(write).await
    }
    async fn receipt(&self, command: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        self.log.receipt(command).await
    }
    async fn latest_sequence(&self, thread: Option<&ThreadId>) -> Result<i64, SinkError> {
        self.log.latest_sequence(thread).await
    }
    fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.log.subscribe(subscription)
    }
}

#[async_trait]
impl Reads for Store {
    async fn find_thread(&self, thread: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let reads = locked(&self.records).clone();
        reads.find_thread(thread).await
    }
    async fn thread_records(
        &self,
        thread: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let mut reads = locked(&self.records).clone();
        // As the tables do: also what the thread's nodes own in other threads.
        let others = reads.threads.values();
        let mut others: Vec<_> = others
            .flat_map(|records| records.provider_threads.clone())
            .filter(|native| native.app_thread_id.as_ref() != Some(thread))
            .collect();
        if let Some(records) = reads.threads.get_mut(thread) {
            others.retain(|native| {
                let mut nodes = records.nodes.iter();
                nodes.any(|node| Some(&node.id) == native.owner_node_id.as_ref())
            });
            records.provider_threads.append(&mut others);
            if let Some(ids) = &filter.subagent_ids {
                records.subagents.retain(|task| ids.contains(&task.id));
            }
        }
        reads.thread_records(thread, fields, filter).await
    }
    async fn turn_item(
        &self,
        thread: &ThreadId,
        item: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let reads = locked(&self.records).clone();
        reads.turn_item(thread, item).await
    }
}

/// Notes what was written and counts the calls that have not returned, so that
/// a test knows when a database on other threads is done.
pub struct Noted<S: ?Sized> {
    pub inner: Arc<S>,
    pub busy: Arc<Busy>,
    /// Events and effects as JSON, as they were stored.
    pub journal: Mutex<Vec<Value>>,
}

#[derive(Default)]
pub struct Busy {
    calls: AtomicUsize,
    returned: Notify,
}

struct Calling<'a>(&'a Busy);

impl Busy {
    fn call(&self) -> Calling<'_> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Calling(self)
    }

    /// Until nothing is called any more, not even by what an answer set off.
    pub async fn done(&self, clock: &ManualClock) {
        loop {
            clock.advance(Duration::ZERO).await;
            if self.calls.load(Ordering::Relaxed) == 0 {
                return;
            }
            self.returned.notified().await;
        }
    }
}

impl Drop for Calling<'_> {
    fn drop(&mut self) {
        self.0.calls.fetch_sub(1, Ordering::Relaxed);
        self.0.returned.notify_one();
    }
}

impl<S: ?Sized> Noted<S> {
    pub fn new(inner: Arc<S>, busy: &Arc<Busy>) -> Arc<Self> {
        let (busy, journal) = (Arc::clone(busy), Mutex::default());
        Arc::new(Self {
            inner,
            busy,
            journal,
        })
    }
}

#[async_trait]
impl<S: EventSink + ?Sized> EventSink for Noted<S> {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        self.inner.commit_command(commit).await
    }
    async fn commit_rejected(&self, no: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        self.inner.commit_rejected(no).await
    }
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        let _calling = self.busy.call();
        let effects = write.effects.clone();
        let written = self.inner.write(write).await?;
        if written.committed {
            let mut journal = locked(&self.journal);
            for stored in &written.events {
                journal.push(serde_json::to_value(&stored.event).expect("an event is JSON"));
            }
            for effect in effects {
                journal.push(json!({ "effect": {
                    "id": effect.id, "commandId": effect.command_id,
                    "threadId": effect.thread_id, "request": effect.request,
                }}));
            }
        }
        Ok(written)
    }
    async fn receipt(&self, command: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        self.inner.receipt(command).await
    }
    async fn latest_sequence(&self, thread: Option<&ThreadId>) -> Result<i64, SinkError> {
        self.inner.latest_sequence(thread).await
    }
    fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.inner.subscribe(subscription)
    }
}

#[async_trait]
impl<S: Reads + ?Sized> Reads for Noted<S> {
    async fn find_thread(&self, thread: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let _calling = self.busy.call();
        self.inner.find_thread(thread).await
    }
    async fn thread_records(
        &self,
        thread: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let _calling = self.busy.call();
        self.inner.thread_records(thread, fields, filter).await
    }
    async fn turn_item(
        &self,
        thread: &ThreadId,
        item: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let _calling = self.busy.call();
        self.inner.turn_item(thread, item).await
    }
}

/// Records the commands and answers each as accepted.
#[derive(Default)]
pub struct Commands {
    pub sent: Mutex<Vec<Command>>,
    locks: KeyedLocks<ThreadId>,
}

#[async_trait]
impl Dispatcher for Commands {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        locked(&self.sent).push(command);
        Ok(Dispatched {
            sequence: 0,
            events: Vec::new(),
            replayed: false,
        })
    }
    async fn lock_thread(&self, thread: &ThreadId) -> ThreadGuard {
        self.locks.thread(thread.clone()).await
    }
}

/// Records what the pump gives it.
#[derive(Default)]
pub struct SessionEvents(
    pub Mutex<Vec<(ThreadId, AdapterEvent)>>,
    /// Storing waits for this.
    pub Mutex<Option<CancellationToken>>,
);

#[async_trait]
impl SessionEventStore for SessionEvents {
    async fn store(
        &self,
        _session: &ProviderSession,
        thread: &ThreadId,
        event: AdapterEvent,
    ) -> Result<(), Cause> {
        let gate = locked(&self.1).clone();
        if let Some(gate) = gate {
            gate.cancelled().await;
        }
        locked(&self.0).push((thread.clone(), event));
        Ok(())
    }
}

/// How the fake agents behave from now on.
#[derive(Default)]
pub struct Behaviour {
    pub features: SessionFeatures,
    pub exclusive: bool,
    /// Opening, closing and interrupting wait for these.
    pub open_gate: Option<CancellationToken>,
    pub close_gate: Option<CancellationToken>,
    pub interrupt_gate: Option<CancellationToken>,
    pub refuse_turns: bool,
    /// Whether the process, and whether any of its threads, works in the
    /// background.
    pub process_works: bool,
    pub threads_work: bool,
    /// What the agents say runs them, instead of Codex.
    pub driver: Option<&'static str>,
    /// The threads whose agent has a server that listens.
    pub servers: Vec<ThreadId>,
    /// The threads somebody looks at.
    pub viewed: Vec<ThreadId>,
    /// Ends what a viewer holds, as a login in a terminal does with Codex.
    pub replaced: CancellationToken,
    pub refuse_archive: bool,
    pub unload_hangs: bool,
    pub idle_timeout_ms: Option<u64>,
    /// The account the agents were opened with, as email and workspace; `None`
    /// for an agent that cannot tell whether its login is still current.
    pub login: Option<(&'static str, &'static str)>,
    /// The instance's settings entry, `None` for a catalog without settings.
    pub settings: Option<Value>,
    /// What the agents were asked, as tests/upstream/runner.ts notes it.
    pub calls: Vec<String>,
}

/// The servers that the agents of [`Behaviour::servers`] have.
pub struct Servers(Arc<Mutex<Behaviour>>);

#[async_trait]
impl AgentServers for Servers {
    async fn listening(&self, threads: &[ThreadId]) -> bool {
        let behaviour = locked(&self.0);
        behaviour.servers.iter().any(|one| threads.contains(one))
    }
}

/// Who looks at the threads of [`Behaviour::viewed`].
struct Viewed(Arc<Mutex<Behaviour>>);

impl ThreadViewers for Viewed {
    fn is_viewed(&self, thread_id: &ThreadId) -> bool {
        locked(&self.0).viewed.contains(thread_id)
    }
}

/// A [`FakeSession`] with a [`Behaviour`].
pub struct Agent {
    pub fake: FakeSession,
    /// The agent's side of its event stream. `None` when the test ended it.
    pub events: Mutex<Option<mpsc::UnboundedSender<Result<AdapterEvent, AdapterError>>>>,
    behaviour: Arc<Mutex<Behaviour>>,
    features: SessionFeatures,
    archived: Mutex<Vec<ProviderThreadId>>,
    pub closed: AtomicBool,
}

impl Agent {
    pub async fn emit(&self, event: AdapterEvent) {
        let events = locked(&self.events).clone().expect("the stream is open");
        events.send(Ok(event)).expect("somebody reads");
    }

    /// The stream ends with an error, as when the process is gone.
    pub async fn fail(&self, error: AdapterError) {
        let events = locked(&self.events).clone().expect("the stream is open");
        events.send(Err(error)).expect("somebody reads");
    }

    /// The process is gone: its stream ends without a word.
    pub fn die(&self) {
        locked(&self.events).take();
    }

    pub fn closes(&self) -> usize {
        let calls = self.fake.calls();
        let closes = calls.iter().filter(|call| matches!(call, Call::Close));
        closes.count()
    }

    fn call(&self, call: String) {
        locked(&self.behaviour).calls.push(call);
    }

    async fn unload(&self, how: &str, thread: &ProviderThread) {
        if locked(&self.behaviour).unload_hangs {
            std::future::pending().await
        }
        self.call(format!("{how}:{}", thread.id));
    }

    async fn wait(&self, gate: fn(&Behaviour) -> &Option<CancellationToken>) {
        let gate = gate(&locked(&self.behaviour)).clone();
        if let Some(gate) = gate {
            gate.cancelled().await;
        }
    }
}

#[async_trait]
impl SessionRuntime for Agent {
    fn instance_id(&self) -> &ProviderInstanceId {
        self.fake.instance_id()
    }
    fn driver(&self) -> &ProviderDriverKind {
        self.fake.driver()
    }
    fn provider_session(&self) -> &ProviderSession {
        self.fake.provider_session()
    }
    fn features(&self) -> SessionFeatures {
        self.features
    }
    fn idle_timeout_ms(&self) -> Option<u64> {
        locked(&self.behaviour).idle_timeout_ms
    }
    fn is_usage_login_current(&self, retry: Option<(&str, &str)>) -> Option<bool> {
        let login = locked(&self.behaviour).login?;
        Some(retry.is_none_or(|retry| retry == login))
    }
    /// Every agent here can copy a session and compact the copy.
    async fn prepare_compaction(
        &self,
        _thread: &ProviderThread,
        _selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        Ok(Some(PreparedCompaction {
            native_thread_id: "copy".to_owned(),
            source_native_thread_id: "source".to_owned(),
            cut_point: "cut".to_owned(),
            after_token_count: None,
            tokens_at_cut: None,
        }))
    }
    async fn discard_prepared_compaction(&self, _prepared: &PreparedCompaction) {}
    /// Upstream's fake adapter has Codex's policy.
    fn viewed_idle_timeout_ms(&self) -> Option<u64> {
        Some(8 * 60 * 1000)
    }
    async fn viewed_idle_invalidated(&self) {
        let replaced = locked(&self.behaviour).replaced.clone();
        replaced.cancelled().await;
    }
    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        let behaviour = locked(&self.behaviour);
        thread.map_or(behaviour.process_works, |_| behaviour.threads_work)
    }
    async fn unload_thread(
        &self,
        thread: &ProviderThread,
        _await_closed: bool,
    ) -> Result<(), AdapterError> {
        self.unload("unload", thread).await;
        Ok(())
    }
    async fn archive_thread(&self, thread: &ProviderThread) -> Result<(), AdapterError> {
        self.unload("archive", thread).await;
        if locked(&self.behaviour).refuse_archive {
            return Err(self.unsupported("this archive"));
        }
        locked(&self.archived).push(thread.id.clone());
        Ok(())
    }
    fn is_thread_archived(&self, thread: &ProviderThread) -> bool {
        locked(&self.archived).contains(&thread.id)
    }
    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        self.fake.ensure_thread(input).await
    }
    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        self.call("resume".into());
        locked(&self.archived).retain(|native| *native != input.provider_thread.id);
        // Another thread than the one it was asked for would be a fork.
        let native = input.provider_thread.clone();
        self.fake.resume_thread(input).await.map(|_| native)
    }
    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.fake.start_turn(input).await?;
        if locked(&self.behaviour).refuse_turns {
            return Err(self.unsupported("this turn"));
        }
        Ok(())
    }
    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        self.fake.steer_turn(input).await
    }
    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.fake.interrupt_turn(input).await?;
        self.wait(|behaviour| &behaviour.interrupt_gate).await;
        Ok(())
    }
    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.fake.respond_to_request(input).await
    }
    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        self.fake.read_thread_snapshot(thread).await
    }
    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        self.fake.rollback_thread(input).await
    }
    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        let app_thread_id = Some(input.target_thread);
        Ok(ProviderThread {
            app_thread_id,
            ..input.source
        })
    }
    async fn close(&self) {
        self.fake.close().await;
        self.call("close".into());
        self.wait(|behaviour| &behaviour.close_gate).await;
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// Opens [`Agent`]s and keeps them, in order.
pub struct Adapter {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
    clock: ManualClock,
    pub behaviour: Arc<Mutex<Behaviour>>,
    pub agents: Mutex<Vec<Arc<Agent>>>,
    pub opened: Mutex<Vec<OpenSession>>,
}

impl Adapter {
    pub fn new(clock: ManualClock) -> Arc<Self> {
        Arc::new(Self {
            instance: id("codex"),
            driver: id("codex"),
            clock,
            behaviour: Arc::default(),
            agents: Mutex::default(),
            opened: Mutex::default(),
        })
    }
}

#[async_trait]
impl ProviderAdapter for Adapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(capabilities(false))
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(SelectionTransition::ApplyOnNextTurn)
    }
    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        let (gate, exclusive, features) = {
            let behaviour = locked(&self.behaviour);
            let gate = behaviour.open_gate.clone();
            (gate, behaviour.exclusive, behaviour.features)
        };
        if let Some(gate) = gate {
            gate.cancelled().await;
        }
        let mut session = session(&input.provider_session_id, exclusive);
        if let Some(driver) = locked(&self.behaviour).driver {
            session.driver = id(driver);
        }
        let thread_id = input.thread_id.clone();
        locked(&self.opened).push(input);
        let now = talia_prims::Clock::now_millis(&self.clock);
        session.created_at = Timestamp::from_epoch_millis(now).expect("a time");
        session.updated_at = session.created_at;
        let thread = provider_thread("provider-thread:1", thread_id.as_str(), session.id.as_str());
        let (fake, send, events) = FakeSession::new(session, thread);
        let agent = Arc::new(Agent {
            fake,
            events: Mutex::new(Some(send)),
            behaviour: Arc::clone(&self.behaviour),
            features,
            archived: Mutex::default(),
            closed: AtomicBool::new(false),
        });
        locked(&self.agents).push(Arc::clone(&agent));
        Ok(OpenAdapterSession {
            runtime: agent,
            events,
        })
    }
}

pub fn parsed<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("a record")
}

/// Upstream's `CodexProviderCapabilities`, which its fake adapter has.
pub fn capabilities(exclusive: bool) -> ProviderCapabilities {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/capabilities.json");
    let text = std::fs::read_to_string(path).expect("the file is part of the tests");
    let mut value: Value = serde_json::from_str(&text).expect("JSON");
    value["sessions"]["supportsMultipleProviderThreadsPerSession"] = json!(!exclusive);
    parsed(value)
}

const AT: &str = "1970-01-01T00:00:00.000Z";

pub fn session(id: &ProviderSessionId, exclusive: bool) -> ProviderSession {
    parsed(json!({
        "id": id, "driver": "codex", "providerInstanceId": "codex", "status": "ready",
        "cwd": "/", "model": "gpt-5.4", "capabilities": capabilities(exclusive),
        "createdAt": AT, "updatedAt": AT, "lastError": null,
    }))
}

pub fn provider_thread(id: &str, thread: &str, session: &str) -> ProviderThread {
    parsed(json!({
        "id": id, "driver": "codex", "providerInstanceId": "codex",
        "providerSessionId": session, "appThreadId": thread, "ownerNodeId": null,
        "nativeThreadRef": { "driver": "codex", "nativeId": id, "strength": "strong" },
        "nativeConversationHeadRef": null, "status": "idle", "firstRunOrdinal": null,
        "lastRunOrdinal": null, "handoffIds": [], "forkedFrom": null,
        "createdAt": AT, "updatedAt": AT,
    }))
}

pub fn thread(id: &str) -> Thread {
    parsed(json!({
        "createdBy": "user", "creationSource": "web", "id": id, "projectId": "project:1",
        "title": "A thread", "providerInstanceId": "codex",
        "modelSelection": { "instanceId": "codex", "model": "gpt-5.4" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
        "worktreePath": null, "activeProviderThreadId": null,
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id },
        "forkedFrom": null, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
        "settledOverride": null, "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
    }))
}

pub fn event(thread: &str, kind: &str, payload: &impl serde::Serialize) -> Value {
    json!({ "id": "event:seed", "threadId": thread, "occurredAt": AT, "type": kind, "payload": payload })
}

pub fn policy() -> RuntimePolicy {
    RuntimePolicy {
        runtime_mode: parsed(json!("full-access")),
        interaction_mode: parsed(json!("default")),
        cwd: None,
        approval_policy: None,
        sandbox_policy: None,
        max_runtime_mode: None,
        workspace: None,
        environment: Default::default(),
    }
}

pub fn selection() -> ModelSelection {
    parsed(json!({ "instanceId": "codex", "model": "gpt-5.4" }))
}

pub fn opening(thread: &str, session: &str) -> OpenSession {
    OpenSession {
        thread_id: id(thread),
        provider_session_id: id(session),
        model_selection: selection(),
        runtime_policy: policy(),
        allow_prompt_suggestions: false,
        background_compaction: false,
        resume_from: None,
        initial_native_thread_id: None,
        item_identity_v2: false,
    }
}

pub fn turn(thread_id: &str, provider_thread_id: &str, ordinal: i64) -> StartTurn {
    StartTurn {
        app_thread: thread(thread_id),
        thread_id: id(thread_id),
        run_id: id(&format!("run:{ordinal}")),
        run_ordinal: ordinal,
        native_thread_has_turns: None,
        provider_turn_ordinal: ordinal,
        restart_continuation_of: None,
        resume: false,
        attempt_id: id(&format!("attempt:{ordinal}")),
        root_node_id: id(&format!("node:{ordinal}")),
        provider_thread: provider_thread(provider_thread_id, thread_id, "session:1"),
        message: TurnMessage {
            message_id: id("message:1"),
            text: "Hello".into(),
            attachments: Vec::new(),
            created_by: "user".into(),
            creation_source: "web".into(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        },
        inline_context_length: None,
        model_selection: selection(),
        runtime_policy: policy(),
        app_context: Vec::new(),
        agent_feedback: None,
    }
}

/// The end of the turn [`turn`] started.
pub fn terminal(provider_thread_id: &str, ordinal: i64) -> AdapterEvent {
    AdapterEvent::TurnTerminal {
        provider_thread: id(provider_thread_id),
        turn: id(&format!("turn:{ordinal}")),
        run_ordinal: ordinal,
        status: TerminalStatus::Completed { reason: None },
        disposition: Disposition::Reusable,
        prompt_dropped: false,
        retained_requests: None,
    }
}

/// What was said about the live output of commands.
#[derive(Default)]
pub struct CommandOutputs(pub Mutex<Vec<String>>);

impl CommandOutput for CommandOutputs {
    fn append(&self, thread_id: &ThreadId, item_id: &TurnItemId, chunk: &str, replace: bool) {
        let how = if replace { "replace" } else { "append" };
        locked(&self.0).push(format!("{how} {thread_id} {item_id} {chunk}"));
    }

    fn finish(&self, thread_id: &ThreadId, item_id: &TurnItemId) {
        locked(&self.0).push(format!("finish {thread_id} {item_id}"));
    }
}

/// Numbers the credentials it gives and writes down what becomes of them.
#[derive(Default)]
pub struct Credentials {
    given: Mutex<u32>,
    pub log: Arc<Mutex<Vec<String>>>,
    /// While set, a preparation waits for it.
    pub held: Mutex<Option<CancellationToken>>,
}

#[async_trait]
impl McpCredentials for Credentials {
    async fn prepare(&self, thread_id: &ThreadId, instance: &ProviderInstanceId) -> McpLease {
        let number = {
            let mut given = locked(&self.given);
            *given += 1;
            *given
        };
        locked(&self.log).push(format!("{number} for {thread_id} on {instance}"));
        let held = locked(&self.held).clone();
        if let Some(held) = held {
            held.cancelled().await;
        }
        let (log, routes) = (Arc::clone(&self.log), Arc::clone(&self.log));
        McpLease(
            Some(Box::new(move || {
                locked(&log).push(format!("{number} revoked"));
            })),
            Some(Box::new(move || {
                locked(&routes).push(format!("{number} routes ended"));
            })),
        )
    }
    fn touch(&self, thread_id: &ThreadId) {
        locked(&self.log).push(format!("touch {thread_id}"));
    }
    async fn revoke_thread(&self, thread_id: &ThreadId) {
        locked(&self.log).push(format!("revoke {thread_id}"));
    }
}

impl Credentials {
    /// What happened since the last look.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *locked(&self.log))
    }
}

/// The manager with everything around it.
/// Whether the credentials of the one instance are changing.
#[derive(Default)]
pub struct SignIns {
    pub changing: AtomicBool,
    pub access: CancellationToken,
}

impl SignInGate for SignIns {
    fn admit(&self, instance: &ProviderInstanceId) -> Result<SignInPass, Cause> {
        assert_eq!(instance.as_str(), "codex");
        if self.changing.load(Ordering::Relaxed) {
            return Err(cause(UserFacing("Signing in.".to_owned())));
        }
        Ok(SignInPass(vec![self.access.clone()]))
    }
}

pub struct World {
    pub clock: ManualClock,
    pub store: Arc<Store>,
    pub commands: Arc<Commands>,
    pub session_events: Arc<SessionEvents>,
    pub command_output: Arc<CommandOutputs>,
    pub adapter: Arc<Adapter>,
    pub credentials: Arc<Credentials>,
    pub sign_ins: Arc<SignIns>,
    pub manager: SessionManager,
}

pub struct Catalog(pub Arc<Adapter>);

struct Settings(ServerSettings);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::new(self.0.clone())
    }
}

#[async_trait]
impl AdapterCatalog for Catalog {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let adapter: Arc<dyn ProviderAdapter> = Arc::clone(&self.0) as _;
        (*instance == self.0.instance).then_some(adapter)
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        vec![self.0.instance.clone()]
    }
    async fn instance_settings(&self, instance: &ProviderInstanceId) -> Option<Value> {
        let settings = locked(&self.0.behaviour).settings.clone();
        settings.filter(|_| *instance == self.0.instance)
    }
}

impl World {
    /// With `thread:1` and `thread:2`.
    pub fn new() -> Self {
        let world = Self::empty();
        for name in ["thread:1", "thread:2"] {
            world
                .store
                .seed(event(name, "thread.created", &thread(name)));
        }
        world
    }

    pub fn empty() -> Self {
        Self::on(Arc::default())
    }

    /// A server that starts on what another one left.
    pub fn on(store: Arc<Store>) -> Self {
        let (sink, reads) = (Arc::clone(&store) as _, Arc::clone(&store) as _);
        Self {
            store,
            ..Self::with(ManualClock::at(0), sink, reads)
        }
    }

    /// With another store than [`Store`], which is then unused.
    pub fn with(clock: ManualClock, sink: Arc<dyn EventSink>, reads: Arc<dyn Reads>) -> Self {
        Self::built(clock, sink, reads, Want::absent())
    }

    /// Like [`World::new`], with these settings.
    pub fn with_settings(settings: Value) -> Self {
        let store: Arc<Store> = Arc::default();
        let (sink, reads) = (Arc::clone(&store) as _, Arc::clone(&store) as _);
        let settings = Want::ready(Arc::new(Settings(parsed(settings))) as _);
        let world = Self {
            store,
            ..Self::built(ManualClock::at(0), sink, reads, settings)
        };
        for name in ["thread:1", "thread:2"] {
            world
                .store
                .seed(event(name, "thread.created", &thread(name)));
        }
        world
    }

    fn built(
        clock: ManualClock,
        sink: Arc<dyn EventSink>,
        reads: Arc<dyn Reads>,
        settings: Want<dyn SettingsReader>,
    ) -> Self {
        let commands = Arc::new(Commands::default());
        let session_events = Arc::new(SessionEvents::default());
        let adapter = Adapter::new(clock.clone());
        let command_output = Arc::new(CommandOutputs::default());
        let credentials = Arc::new(Credentials::default());
        let sign_ins = Arc::new(SignIns::default());
        let env = Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        };
        let manager = SessionManager::new(SessionDeps {
            env: Need::ready(Arc::new(env)),
            catalog: Need::ready(Arc::new(Catalog(Arc::clone(&adapter)))),
            sink: Need::ready(sink),
            reads: Need::ready(reads),
            dispatcher: Need::ready(Arc::clone(&commands) as _),
            settings,
            session_events: Want::ready(Arc::clone(&session_events) as _),
            command_output: Want::ready(Arc::clone(&command_output) as _),
            sign_ins: Want::ready(Arc::clone(&sign_ins) as _),
            broken: Want::absent(),
            attachment_texts: Want::absent(),
            scopes: Want::absent(),
            mcp: Want::ready(Arc::clone(&credentials) as _),
            agent_servers: Want::ready(Arc::new(Servers(Arc::clone(&adapter.behaviour))) as _),
            viewers: Want::ready(Arc::new(Viewed(Arc::clone(&adapter.behaviour))) as _),
            native_log: Want::absent(),
        });
        Self {
            clock,
            store: Arc::default(),
            commands,
            session_events,
            command_output,
            adapter,
            credentials,
            sign_ins,
            manager,
        }
    }

    pub fn behave(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut locked(&self.adapter.behaviour));
    }

    pub async fn open(&self, thread: &str, session: &str) -> Arc<dyn SessionRuntime> {
        let opened = self.manager.open(opening(thread, session)).await;
        opened.unwrap_or_else(|error| panic!("the session did not open: {error:?}"))
    }

    pub async fn events(&self, session: &str) -> AdapterEvents {
        let events = self.manager.turn_events(&id(session), &[]).await;
        events.expect("the session is live")
    }

    pub async fn release(&self, session: &str, reason: ReleaseReason) {
        let released = self.manager.release(&id(session), reason, None).await;
        released.expect("the release is stored");
    }

    pub fn agent(&self, index: usize) -> Arc<Agent> {
        Arc::clone(&locked(&self.adapter.agents)[index])
    }

    pub fn agents(&self) -> usize {
        locked(&self.adapter.agents).len()
    }

    pub async fn is_live(&self, session: &str) -> bool {
        self.manager.get(&id(session)).await.is_some()
    }

    /// Lets every task run until it waits for something.
    pub async fn settle(&self) {
        self.clock.advance(Duration::ZERO).await;
    }
}
