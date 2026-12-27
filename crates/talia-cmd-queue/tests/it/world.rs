//! The queue on an answer's starting point, with its clock and its ids.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Phase, Registry, Want};
use talia_cmd_fork::CmdFork;
use talia_cmd_message::{MessageDispatch, Services as MessageServices};
use talia_cmd_queue::CmdQueue;
use talia_contracts::stored as encoded;
use talia_engine::EngineFeature;
use talia_fold::MemoryOverlay;
use talia_kernel::testing::{FakeSink, id};
use talia_kernel::{
    Cause, ClaimedEffect, CommandCommit, CommandHandler, CommandReceipt, Committed, Decide,
    DispatchError, Dispatcher, Env, EventSink, EventStream, Lane, OrchestrationRegistry, Outbox,
    Overlay, PendingEffect, PolicyResolver, QueueControl, Reactor, ReactorList, Reads,
    ReceiptStatus, RejectedCommand, Sessions, SettingsReader, SinkError, Subscription, Write,
    Written, cause,
};
use talia_model::*;
use talia_prims::{ManualClock, UuidSource};
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, RuntimePolicy,
    SelectionTransition,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::busy::Busy;
use crate::stored::{Stored, parse};

pub const THREAD: &str = "thread:queue";

pub fn answer(name: &str) -> Value {
    let path = format!(
        "{}/tests/upstream/expected/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let mut answer = serde_json::from_str(&text).unwrap();
    talia_agent_names::told(&mut answer);
    answer
}

/// What upstream's queue wrote, without what its turn start wrote.
pub fn queue_writes(answer: &Value) -> Vec<Value> {
    let writes = answer["writes"].as_array().unwrap().iter();
    let writes = writes.filter(|write| write["method"] == "writeWithEffects");
    writes.cloned().collect()
}

/// A command the queue sends a message with.
fn is_follow_up(row: &Value) -> bool {
    let command = row["command_id"].as_str();
    command.is_some_and(|id| {
        id.starts_with("command:unread-steer") || id.starts_with("server:dropped-steer")
    })
}

/// What upstream's queue wrote and what the commands it sent wrote, in order.
pub fn all_writes(answer: &Value) -> Vec<Value> {
    let mut writes: Vec<Value> = Vec::new();
    let mut plain = queue_writes(answer).into_iter().peekable();
    for row in answer["events"].as_array().unwrap() {
        if let Some(write) = plain.next_if(|write| write["events"][0]["id"] == row["event_id"]) {
            writes.push(write);
        }
        if !is_follow_up(row) {
            continue;
        }
        if writes
            .last()
            .is_none_or(|last| last["commandId"] != row["command_id"])
        {
            writes.push(json!({ "commandId": row["command_id"], "events": [], "effects": [] }));
        }
        let events = writes.last_mut().unwrap()["events"].as_array_mut();
        let mut event = event_of(row);
        // The answer holds the item with the place the store gave it
        // (`TurnItemPositionStore.ts`); a write has the one that was asked for.
        if row["command_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("server:"))
            && let Some(ordinal) = event["payload"]["ordinal"].as_u64()
            && event["type"] == "turn-item.updated"
        {
            event["payload"]["ordinal"] = json!(ordinal % 1_000_000);
        }
        events.unwrap().push(event);
    }
    writes.extend(plain);
    // A notice to a thread that is idle starts its run at once; a message queued
    // behind a run has no effect yet.
    let effects = answer["effects"].as_array().into_iter().flatten();
    for row in effects.filter(|row| is_follow_up(row)) {
        assert!(starts_a_run(row), "a queued message has no effect yet");
        let write = writes
            .iter_mut()
            .find(|write| write["commandId"] == row["command_id"]);
        let request: Value = serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
        let effects = write.unwrap()["effects"].as_array_mut().unwrap();
        effects.push(json!({
            "id": row["effect_id"],
            "commandId": row["command_id"],
            "threadId": row["thread_id"],
            "request": request,
        }));
    }
    writes
}

/// Whether an effect row is the start of the run of a dropped steer's notice.
fn starts_a_run(row: &Value) -> bool {
    let command = row["command_id"].as_str().unwrap_or_default();
    command.starts_with("server:dropped-steer") && row["effect_type"] == "provider-turn.start"
}

/// Hands out the ids upstream drew, in its order.
struct Drawn {
    v7: Mutex<VecDeque<String>>,
    v4: Mutex<VecDeque<String>>,
}

impl Drawn {
    fn by(answer: &Value) -> Self {
        let known = answer["before"].to_string();
        let (mut v7, mut v4) = (VecDeque::new(), VecDeque::new());
        for write in all_writes(answer) {
            for effect in write["effects"].as_array().into_iter().flatten() {
                let (_, unique) = effect["id"].as_str().unwrap().rsplit_once(':').unwrap();
                // A command's effect is named by its run; the queue's own by an
                // id it drew.
                let command = effect["commandId"].as_str().unwrap_or_default();
                if effect["request"]["type"] == "provider-turn.start"
                    && !command.starts_with("server:dropped-steer")
                {
                    v7.push_back(unique.to_owned());
                }
            }
            for event in write["events"].as_array().unwrap() {
                let id = event["id"].as_str().unwrap();
                v7.push_back(id.strip_prefix("event:").unwrap().to_owned());
                let session = event["payload"]["providerSessionId"].as_str();
                let kind = event["type"].as_str();
                if let Some("context-transfer.created" | "context-handoff.updated") = kind {
                    let id = event["payload"]["id"].as_str().unwrap();
                    v4.push_back(id.rsplit(':').next().unwrap().to_owned());
                }
                if event["type"] == "provider-thread.updated"
                    && let Some(session) =
                        session.filter(|id| !known.contains(id) && !id.ends_with(":shared"))
                {
                    v4.push_back(session.rsplit(':').next().unwrap().to_owned());
                }
            }
        }
        Self {
            v7: Mutex::new(v7),
            v4: Mutex::new(v4),
        }
    }
}

fn next(ids: &Mutex<VecDeque<String>>) -> String {
    let next = ids.lock().unwrap().pop_front();
    next.unwrap_or_else(|| "one-more-than-upstream-drew".to_owned())
}

impl UuidSource for Drawn {
    fn v4(&self) -> String {
        next(&self.v4)
    }
    fn v7(&self) -> String {
        next(&self.v7)
    }
}

struct Agent {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
    capabilities: ProviderCapabilities,
    transition: SelectionTransition,
    continuation_key: Option<String>,
}

#[async_trait]
impl ProviderAdapter for Agent {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    fn continuation_key(&self) -> String {
        let own = format!("{}:instance:{}", self.driver, self.instance);
        self.continuation_key.clone().unwrap_or(own)
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(self.capabilities.clone())
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        Ok(self.transition.clone())
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        panic!("the queue opens no session")
    }
}

struct Agents(Vec<Arc<Agent>>);

#[async_trait]
impl AdapterCatalog for Agents {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let found = self.0.iter().find(|agent| agent.instance == *instance);
        found.map(|agent| agent.clone() as Arc<dyn ProviderAdapter>)
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        self.0.iter().map(|agent| agent.instance.clone()).collect()
    }
}

struct Folder;

#[async_trait]
impl PolicyResolver for Folder {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        _include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        let worktree = thread.worktree_path.as_ref();
        let cwd = worktree.map_or("/workspace", |path| path.as_str());
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: Some(cwd.to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
    }
}

/// The effects and the log of one answer.
pub struct Log {
    pub stored: Arc<Stored>,
    settled: Notify,
    /// What was written, as the answers have it.
    pub writes: Mutex<Vec<Value>>,
    wrote: Notify,
    sink: FakeSink,
    /// The commands that cannot be stored.
    pub broken: Mutex<Vec<String>>,
    /// How many of the next waits for an effect cannot read it.
    pub unreadable: AtomicU32,
}

impl Log {
    /// Ends an effect. Whoever waits for it goes on.
    pub fn settle(&self, effect_id: &str, status: &str) {
        for row in self.stored.effects.lock().unwrap().iter_mut() {
            if row["effect_id"] == effect_id {
                row["status"] = json!(status);
            }
        }
        self.settled.notify_waiters();
    }

    /// Waits for the next write.
    pub async fn next_write(&self) -> Value {
        self.wrote.notified().await;
        self.writes.lock().unwrap().last().unwrap().clone()
    }

    fn record(&self, command_id: Option<&CommandId>, events: &[Event], effects: &[PendingEffect]) {
        let events = encoded::to_value(events).unwrap();
        for event in events.as_array().unwrap() {
            let kind = event["type"].as_str().unwrap();
            let thread = event["threadId"].as_str().unwrap();
            self.stored.apply(thread, kind, &event["payload"]);
        }
        let effects = effects.iter().map(|effect| {
            let mut written = json!({
                "id": effect.id,
                "commandId": effect.command_id,
                "threadId": effect.thread_id,
                "request": effect.request,
            });
            if let Some(at) = effect.available_at {
                written["availableAt"] = json!(at);
            }
            written
        });
        let effects: Vec<Value> = effects.collect();
        let mut written = json!({ "events": events, "effects": effects });
        if let Some(command_id) = command_id {
            written["commandId"] = json!(command_id);
        }
        self.writes.lock().unwrap().push(written);
        self.wrote.notify_one();
    }

    fn status(&self, effect_id: &str) -> Option<String> {
        let effects = self.stored.effects.lock().unwrap();
        let row = effects.iter().find(|row| row["effect_id"] == effect_id);
        row.map(|row| row["status"].as_str().unwrap().to_owned())
    }
}

#[async_trait]
impl Outbox for Log {
    async fn claim_next(&self, _: Lane, _: &str) -> Result<Option<ClaimedEffect>, SinkError> {
        panic!("the queue runs no effect")
    }
    async fn next_due(&self, _: Lane) -> Result<Option<Timestamp>, SinkError> {
        panic!("the queue runs no effect")
    }
    async fn wait_available(&self, _: Lane) {
        panic!("the queue runs no effect")
    }
    async fn succeed(&self, _: &str, _: &str) -> Result<bool, SinkError> {
        panic!("the queue runs no effect")
    }
    async fn retry(&self, _: &str, _: &str, _: &str, _: u64) -> Result<bool, SinkError> {
        panic!("the queue runs no effect")
    }
    async fn fail(&self, _: &str, _: &str, _: &str) -> Result<bool, SinkError> {
        panic!("the queue runs no effect")
    }
    async fn wait_settled(&self, effect_id: &str) -> Result<bool, SinkError> {
        let fails = |left: u32| left.checked_sub(1);
        let order = Ordering::Relaxed;
        if self.unreadable.try_update(order, order, fails).is_ok() {
            return Err(SinkError::Write {
                event_count: 0,
                cause: Some(cause("the database is busy")),
            });
        }
        loop {
            let settled = self.settled.notified();
            match self.status(effect_id).as_deref() {
                Some("pending" | "running") => settled.await,
                ended => return Ok(ended == Some("failed")),
            }
        }
    }
    async fn unsettled_of_command(
        &self,
        command_id: &CommandId,
    ) -> Result<Option<String>, SinkError> {
        Ok(self.stored.unsettled("command_id", command_id.as_str()))
    }
    async fn reconcile_after_process_loss(&self) -> Result<(usize, usize), SinkError> {
        panic!("the queue runs no effect")
    }
}

#[async_trait]
impl EventSink for Log {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        let command_id = commit.command_id.clone();
        if { self.broken.lock().unwrap() }.contains(&command_id.to_string()) {
            return Err(SinkError::Write {
                event_count: commit.events.len(),
                cause: Some(cause("the disk is full")),
            });
        }
        let known = self.sink.receipt(&command_id).await?;
        assert_eq!(known, None, "a message is sent once");
        self.record(Some(&command_id), &commit.events, &commit.effects);
        self.sink.commit_command(commit).await
    }
    async fn commit_rejected(&self, command: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        self.sink.commit_rejected(command).await
    }
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        let empty = write.events.is_empty() && write.effects.is_empty();
        assert!(!empty, "an empty write");
        assert_eq!(write.command_id, None);
        self.record(None, &write.events, &write.effects);
        self.sink.write(write).await
    }
    async fn receipt(&self, command: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        let receipts = self.stored.receipts.iter();
        let mut earlier = receipts.filter(|row| row["command_id"] == json!(command));
        let Some(row) = earlier.next() else {
            return self.sink.receipt(command).await;
        };
        Ok(Some(CommandReceipt {
            command_id: command.clone(),
            thread_id: parse(&row["aggregate_id"]),
            command_type: parse(&row["command_type"]),
            accepted_at: parse(&row["accepted_at"]),
            result_sequence: parse(&row["result_sequence"]),
            status: match row["status"] == "rejected" {
                true => ReceiptStatus::Rejected,
                false => ReceiptStatus::Accepted,
            },
            error: parse(&row["error"]),
        }))
    }
    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        panic!("the queue reads no sequence")
    }
    fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.sink.subscribe(subscription)
    }
}

/// The rest of a server around the queue and the engine.
struct Rest {
    env: Arc<Env>,
    log: Arc<Log>,
    agents: Arc<Agents>,
    sessions: Arc<Busy>,
    settings: Option<Arc<dyn SettingsReader>>,
    promoted: Arc<Promoted>,
    needs: Mutex<Option<Needs>>,
}

/// Takes the commands that send a queued message into a turn. What they decide
/// is compared in `talia-cmd-message`.
#[derive(Default)]
pub struct Promoted(pub Mutex<Vec<Value>>);

#[async_trait]
impl CommandHandler for Promoted {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let Command::Client(client) = command else {
            panic!("{command:?}")
        };
        self.0.lock().unwrap().push(json!(client));
        Err(cx.reject(command, "Not now."))
    }
}

type Needs = (
    Need<dyn Dispatcher>,
    Need<dyn QueueControl>,
    Need<ReactorList>,
);

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "test"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(self.env.clone());
        app.provides::<dyn Reads>(self.log.stored.clone());
        app.provides::<dyn EventSink>(self.log.clone());
        app.provides::<dyn Outbox>(self.log.clone());
        app.provides::<dyn Overlay>(Arc::new(MemoryOverlay));
        app.provides::<dyn AdapterCatalog>(self.agents.clone());
        app.provides::<dyn PolicyResolver>(Arc::new(Folder));
        app.provides::<dyn Sessions>(self.sessions.clone());
        if let Some(settings) = &self.settings {
            app.provides(settings.clone());
        }
        let message = MessageDispatch::new(MessageServices {
            handoffs: app.wants(),
            adapters: app.wants(),
            policy: app.wants(),
            sessions: Want::absent(),
            queue: app.wants(),
            holds: Want::absent(),
            settings: Want::absent(),
            delegation: Want::absent(),
        });
        app.command("message.dispatch", Arc::new(message));
        app.command("queued-message.promote-to-steer", self.promoted.clone());
        *self.needs.lock().unwrap() = Some((app.needs(), app.needs(), app.needs()));
    }
}

pub struct World {
    pub queue: Arc<dyn QueueControl>,
    pub reactor: Arc<dyn Reactor>,
    pub parked: Arc<dyn Reactor>,
    pub promoted: Arc<Promoted>,
    pub sessions: Arc<Busy>,
    pub log: Arc<Log>,
    pub dispatcher: Arc<dyn Dispatcher>,
    pub clock: ManualClock,
    app: App,
}

impl World {
    pub fn of(answer: &Value) -> Self {
        Self::with(answer, None)
    }

    pub fn with(answer: &Value, settings: Option<Arc<dyn SettingsReader>>) -> Self {
        let log = Arc::new(Log {
            stored: Arc::new(Stored::new(answer)),
            settled: Notify::new(),
            writes: Mutex::default(),
            wrote: Notify::new(),
            sink: FakeSink::default(),
            broken: Mutex::default(),
            unreadable: AtomicU32::new(0),
        });
        let agents = answer["providers"].as_object().unwrap().iter();
        let agents = agents.map(|(instance, agent)| {
            let transition = &agent["selectionTransition"];
            Arc::new(Agent {
                instance: id(instance),
                driver: id(agent["driver"].as_str().unwrap()),
                continuation_key: agent["continuationKey"].as_str().map(str::to_owned),
                capabilities: serde_json::from_value(agent["capabilities"].clone()).unwrap(),
                transition: match transition["type"].as_str() {
                    Some("restart_session") => SelectionTransition::RestartSession,
                    Some("reject") => SelectionTransition::Reject {
                        reason: transition["reason"].as_str().unwrap().to_owned(),
                    },
                    _ => SelectionTransition::ApplyOnNextTurn,
                },
            })
        });
        let now: Timestamp = serde_json::from_value(answer["now"].clone()).unwrap();
        let promoted = Arc::new(Promoted::default());
        let sessions = Arc::new(Busy::before(answer));
        let clock = ManualClock::at(now.epoch_millis());
        let rest = Rest {
            env: Arc::new(Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(Drawn::by(answer)),
            }),
            log: log.clone(),
            agents: Arc::new(Agents(agents.collect())),
            sessions: sessions.clone(),
            settings,
            promoted: promoted.clone(),
            needs: Mutex::default(),
        };
        let app = talia_app::assemble(&[&EngineFeature, &CmdQueue, &CmdFork, &rest]).unwrap();
        let (dispatcher, queue, reactors) = rest.needs.into_inner().unwrap().unwrap();
        let named = |name: &str| {
            let mut all = reactors.get().0.iter();
            all.find(|it| it.name() == name).unwrap().clone()
        };
        Self {
            queue: queue.get().clone(),
            reactor: named("queue"),
            parked: named("parked-steers"),
            promoted,
            sessions,
            log,
            dispatcher: dispatcher.get().clone(),
            clock,
            app,
        }
    }

    /// Runs what the queue does when the server starts.
    pub async fn start(&self) {
        for (phase, feature, hook) in &self.app.start {
            if *feature == CmdQueue.name() {
                assert_eq!(*phase, Phase::RecoverDelegatedTasks);
                hook(CancellationToken::new()).await.unwrap();
            }
        }
    }

    pub async fn stop(&self) {
        for (feature, hook) in &self.app.stop {
            if *feature == CmdQueue.name() {
                hook().await.unwrap();
            }
        }
    }

    pub fn writes(&self) -> Vec<Value> {
        self.log.writes.lock().unwrap().clone()
    }
}

/// The event in a row of upstream's event table.
pub fn event_of(row: &Value) -> Value {
    let payload: Value = serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
    let mut event = json!({
        "id": row["event_id"],
        "threadId": row["stream_id"],
        "type": row["event_type"],
        "occurredAt": row["occurred_at"],
        "payload": payload,
    });
    let metadata: Value = serde_json::from_str(row["metadata_json"].as_str().unwrap()).unwrap();
    for (key, value) in metadata.as_object().unwrap() {
        event[key] = value.clone();
    }
    event
}

pub fn stored_event(row: &Value) -> StoredEvent {
    StoredEvent {
        sequence: row["sequence"].as_i64().unwrap(),
        command_id: serde_json::from_value(row["command_id"].clone()).unwrap(),
        event: serde_json::from_value(event_of(row)).unwrap(),
    }
}
