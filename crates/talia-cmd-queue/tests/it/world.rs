//! The queue on an answer's starting point, with its clock and its ids.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_cmd_queue::{Queue, Services};
use talia_contracts::stored as encoded;
use talia_kernel::testing::{FakeSink, id};
use talia_kernel::{
    Cause, ClaimedEffect, CommandCommit, CommandReceipt, Committed, DispatchError, DispatchOptions,
    Dispatched, Dispatcher, Env, EventSink, EventStream, KeyedLocks, Lane, Outbox, PolicyResolver,
    RejectedCommand, SinkError, Subscription, ThreadGuard, Write, Written,
};
use talia_model::*;
use talia_prims::{ManualClock, UuidSource};
use talia_provider::{
    AdapterCatalog, AdapterError, OpenAdapterSession, OpenSession, ProviderAdapter, RuntimePolicy,
    SelectionTransition,
};
use tokio::sync::Notify;

use crate::stored::Stored;

pub const THREAD: &str = "thread:queue";

pub fn answer(name: &str) -> Value {
    let path = format!(
        "{}/tests/upstream/expected/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&text).unwrap()
}

/// What upstream's queue wrote, without what its turn start wrote.
pub fn queue_writes(answer: &Value) -> Vec<Value> {
    let writes = answer["writes"].as_array().unwrap().iter();
    let writes = writes.filter(|write| write["method"] == "writeWithEffects");
    writes.cloned().collect()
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
        for write in queue_writes(answer) {
            for effect in write["effects"].as_array().into_iter().flatten() {
                let (_, unique) = effect["id"].as_str().unwrap().rsplit_once(':').unwrap();
                if effect["request"]["type"] == "provider-turn.start" {
                    v7.push_back(unique.to_owned());
                }
            }
            for event in write["events"].as_array().unwrap() {
                let id = event["id"].as_str().unwrap();
                v7.push_back(id.strip_prefix("event:").unwrap().to_owned());
                let session = event["payload"]["providerSessionId"].as_str();
                if event["type"] == "provider-thread.updated"
                    && let Some(session) = session.filter(|id| !known.contains(id))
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
}

#[async_trait]
impl ProviderAdapter for Agent {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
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

/// Only its locks are asked for.
#[derive(Default)]
pub struct Locks(KeyedLocks<ThreadId>);

#[async_trait]
impl Dispatcher for Locks {
    async fn dispatch(
        &self,
        _command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        panic!("the queue dispatches nothing")
    }
    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.0.thread(thread_id.clone()).await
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
    async fn commit_command(&self, _commit: CommandCommit) -> Result<Committed, SinkError> {
        panic!("the queue commits no command")
    }
    async fn commit_rejected(&self, _: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        panic!("the queue commits no command")
    }
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        assert!(!write.events.is_empty(), "an empty write");
        assert_eq!(write.command_id, None);
        let events = encoded::to_value(&write.events).unwrap();
        for event in events.as_array().unwrap() {
            let kind = event["type"].as_str().unwrap();
            self.stored.apply(THREAD, kind, &event["payload"]);
        }
        let effects = write.effects.iter().map(|effect| {
            json!({
                "id": effect.id,
                "commandId": effect.command_id,
                "threadId": effect.thread_id,
                "request": effect.request,
            })
        });
        let effects: Vec<Value> = effects.collect();
        let written = json!({ "events": events, "effects": effects });
        self.writes.lock().unwrap().push(written);
        self.wrote.notify_one();
        self.sink.write(write).await
    }
    async fn receipt(&self, _: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        panic!("the queue reads no receipt")
    }
    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        panic!("the queue reads no sequence")
    }
    fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.sink.subscribe(subscription)
    }
}

pub struct World {
    pub queue: Queue,
    pub log: Arc<Log>,
    pub locks: Arc<Locks>,
}

impl World {
    pub fn of(answer: &Value) -> Self {
        Self::with(answer, |_| {})
    }

    pub fn with(answer: &Value, change: impl FnOnce(&mut Services)) -> Self {
        let stored = Arc::new(Stored::new(answer));
        let log = Arc::new(Log {
            stored: stored.clone(),
            settled: Notify::new(),
            writes: Mutex::default(),
            wrote: Notify::new(),
            sink: FakeSink::default(),
        });
        let agents = answer["providers"].as_object().unwrap().iter();
        let agents = agents.map(|(instance, agent)| {
            let transition = &agent["selectionTransition"];
            Arc::new(Agent {
                instance: id(instance),
                driver: id(agent["driver"].as_str().unwrap()),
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
        let env = Env {
            clock: Arc::new(ManualClock::at(now.epoch_millis())),
            uuids: Arc::new(Drawn::by(answer)),
        };
        let locks = Arc::new(Locks::default());
        let mut services = Services {
            env: Need::ready(Arc::new(env)),
            reads: Need::ready(stored),
            sink: Need::ready(log.clone()),
            outbox: Need::ready(log.clone()),
            dispatcher: Need::ready(locks.clone()),
            adapters: Want::ready(Arc::new(Agents(agents.collect()))),
            policy: Want::ready(Arc::new(Folder)),
            sessions: Want::absent(),
            settings: Want::absent(),
            delegation: Want::absent(),
        };
        change(&mut services);
        Self {
            queue: Queue::new(services),
            log,
            locks,
        }
    }

    pub fn writes(&self) -> Vec<Value> {
        self.log.writes.lock().unwrap().clone()
    }
}

/// A row of upstream's event table.
pub fn stored_event(row: &Value) -> StoredEvent {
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
    StoredEvent {
        sequence: row["sequence"].as_i64().unwrap(),
        command_id: serde_json::from_value(row["command_id"].clone()).unwrap(),
        event: serde_json::from_value(event).unwrap(),
    }
}
