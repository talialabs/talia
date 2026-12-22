//! Reads, dispatcher and ids that replay what upstream recorded.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_kernel::testing::FakeSink;
use talia_kernel::{
    CommandCommit, DispatchError, DispatchOptions, Dispatched, Dispatcher, EventSink, ReadError,
    Reads, RecordFilter, ThreadGuard,
};
use talia_model::*;
use talia_prims::UuidSource;
use tokio::sync::watch;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn parse<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

/// A thread's records from upstream's projection JSON.
pub fn records(value: &Value) -> ThreadRecords {
    let mut records = ThreadRecords::of(parse(&value["thread"]));
    records.runs = parse(&value["runs"]);
    records.attempts = parse(&value["attempts"]);
    records.nodes = parse(&value["nodes"]);
    records.subagents = parse(&value["subagents"]);
    records.provider_sessions = parse(&value["providerSessions"]);
    records.provider_threads = parse(&value["providerThreads"]);
    records.provider_turns = parse(&value["providerTurns"]);
    records.runtime_requests = parse(&value["runtimeRequests"]);
    records.messages = parse(&value["messages"]);
    records.plans = parse(&value["plans"]);
    records.turn_items = parse(&value["turnItems"]);
    records.checkpoint_scopes = parse(&value["checkpointScopes"]);
    records.checkpoints = parse(&value["checkpoints"]);
    records.context_handoffs = parse(&value["contextHandoffs"]);
    records.context_transfers = parse(&value["contextTransfers"]);
    records
}

#[derive(Default)]
pub struct TestReads(pub Mutex<HashMap<ThreadId, ThreadRecords>>);

#[async_trait]
impl Reads for TestReads {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(lock(&self.0).get(thread_id).map(|r| r.thread.clone()))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        _fields: &[RecordField],
        _filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let found = lock(&self.0).get(thread_id).cloned();
        found.ok_or_else(|| ReadError::NotFound(thread_id.clone()))
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }

    async fn message_count(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        Ok(lock(&self.0)
            .get(thread_id)
            .map_or(0, |r| r.messages.len() as u64))
    }

    async fn next_turn_item_ordinal(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        let next = |r: &ThreadRecords| {
            r.turn_items
                .iter()
                .filter_map(|item| json!(item)["ordinal"].as_u64())
                .max()
                .map_or(0, |highest| highest + 1)
        };
        Ok(lock(&self.0).get(thread_id).map_or(0, next))
    }
}

/// Hands out the ids upstream drew, then fails.
#[derive(Default)]
pub struct Ids(pub Mutex<VecDeque<String>>);

impl UuidSource for Ids {
    fn v4(&self) -> String {
        lock(&self.0)
            .pop_front()
            .unwrap_or_else(|| "no-id-left".into())
    }
    fn v7(&self) -> String {
        self.v4()
    }
}

/// Answers each command with what upstream's engine answered to the same one.
pub struct Replay {
    pub reads: Arc<TestReads>,
    pub sink: FakeSink,
    pub recorded: Mutex<VecDeque<Value>>,
    pub failures: Mutex<Vec<String>>,
    /// Holds the preparation's commands until the launch has answered.
    pub open: watch::Sender<bool>,
}

impl Replay {
    pub fn new() -> Self {
        Self {
            reads: Arc::default(),
            sink: FakeSink::default(),
            recorded: Mutex::default(),
            failures: Mutex::default(),
            open: watch::Sender::new(false),
        }
    }

    /// Takes over what upstream stored after a command.
    pub async fn apply(&self, dispatch: &Value) {
        let Some(ok) = dispatch.get("ok") else {
            return;
        };
        let stored = records(&dispatch["records"]);
        let command = &dispatch["command"];
        self.sink
            .commit_command(CommandCommit {
                command_id: parse(&command["commandId"]),
                thread_id: stored.thread.id.clone(),
                command_type: kind(command),
                accepted_at: parse(&ok["events"][0]["event"]["occurredAt"]),
                events: Vec::new(),
                effects: Vec::new(),
                cancel_effects: None,
                delegated_completion_only_run: None,
            })
            .await
            .unwrap();
        lock(&self.reads.0).insert(stored.thread.id.clone(), stored);
    }
}

fn kind(command: &Value) -> &'static str {
    let kind = command["type"].as_str().unwrap();
    Command::CLIENT_TYPES
        .iter()
        .find(|known| **known == kind)
        .unwrap()
}

#[async_trait]
impl Dispatcher for Replay {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let id = command.command_id().clone();
        let background = [":workspace", ":release", ":fail"]
            .iter()
            .any(|suffix| id.as_str().ends_with(suffix));
        if background {
            let mut open = self.open.subscribe();
            open.wait_for(|open| *open).await.unwrap();
        }
        let Command::Client(client) = &command else {
            panic!("not a client command");
        };
        let sent = json!(client);
        let next = lock(&self.recorded).pop_front();
        let Some(expected) = next.filter(|next| next["command"] == sent) else {
            lock(&self.failures).push(format!("upstream did not send {sent}"));
            return Err(DispatchError::rejected(&command, "unexpected"));
        };
        if let Some(error) = expected.get("error") {
            return Err(recorded_error(&command, error));
        }
        self.apply(&expected).await;
        let ok = &expected["ok"];
        let events = ok["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stored| {
                Arc::new(StoredEvent {
                    sequence: stored["sequence"].as_i64().unwrap(),
                    command_id: Some(id.clone()),
                    event: parse(&stored["event"]),
                })
            })
            .collect();
        Ok(Dispatched {
            sequence: ok["sequence"].as_i64().unwrap(),
            events,
            replayed: ok["replayed"].as_bool().unwrap(),
        })
    }

    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        unreachable!("a launch takes no lock")
    }
}

fn recorded_error(command: &Command, error: &Value) -> DispatchError {
    let command_id = command.command_id().clone();
    let thread_id = command.thread_id().clone();
    match error["tag"].as_str().unwrap() {
        "OrchestratorThreadAlreadyExistsError" => DispatchError::ThreadExists {
            command_id,
            thread_id,
        },
        "OrchestratorCommandIdConflictError" => {
            let message = error["message"].as_str().unwrap();
            let after = message.split(" handled for thread ").nth(1).unwrap();
            let handled = after.split(" and cannot").next().unwrap();
            DispatchError::CommandIdConflict {
                command_id,
                command_type: command.kind(),
                receipt_thread_id: ThreadId::new(handled).unwrap(),
                command_thread_id: thread_id,
            }
        }
        "DiskFull" => DispatchError::failed(command, talia_kernel::cause("disk full")),
        other => panic!("a recorded {other} is not handled"),
    }
}
