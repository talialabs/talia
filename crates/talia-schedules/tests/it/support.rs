//! A real database, a clock the test moves, threads the test writes down and a
//! stage that takes what the tasks send.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{ClientSession, Need, Want};
use talia_kernel::testing::{CountingUuids, FakeSink};
use talia_kernel::{
    Cause, CommandIntake, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, EventSink,
    ReadError, Reads, RecordFilter, RelayHooks, RelayedDelivery, ScratchFolders, ServerLaunch,
    ServerLaunches, ThreadGuard, WantedWorktree, WorkspaceHold, WorktreeAttempt, WorktreeLaunches,
    WorktreeRefusal,
};
use talia_model::{
    ClientCommand, Command, ProjectId, RecordField, Thread, ThreadId, ThreadRecords, TurnItem,
    TurnItemId,
};
use talia_prims::{DateTimeUtc, ManualClock, SeededRandom, Zone};
use talia_schedules::{Ports, Schedules};
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Column;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::watch;

/// The threads a test knows of.
#[derive(Default)]
pub struct TestReads {
    pub threads: Mutex<HashMap<ThreadId, ThreadRecords>>,
}

#[async_trait]
impl Reads for TestReads {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let threads = self.threads.lock().expect("the threads");
        Ok(threads.get(thread_id).map(|records| records.thread.clone()))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        _fields: &[RecordField],
        _filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let threads = self.threads.lock().expect("the threads");
        threads
            .get(thread_id)
            .cloned()
            .ok_or_else(|| ReadError::NotFound(thread_id.clone()))
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let threads = self.threads.lock().expect("the threads");
        let items = threads.get(thread_id).map(|records| &records.turn_items);
        Ok(items.and_then(|items| {
            let found = items
                .iter()
                .find(|item| matches!(item, TurnItem::UserMessage(item) if &item.id == item_id));
            found.cloned()
        }))
    }
}

/// The instant an ISO time names.
pub fn millis(at: &Value) -> i64 {
    let text = at.as_str().expect("a time");
    let zone = Zone::named("UTC").expect("UTC");
    DateTimeUtc::parse_in(text, &zone).expect("a time").millis()
}

/// A thread of upstream's `makeThread`, as the recordings seed them.
pub fn thread(seed: &Value, now: &str) -> Thread {
    let id = seed["id"].as_str().expect("an id");
    let stamp = |set: &str| (seed[set] == json!(true)).then(|| now.to_owned());
    serde_json::from_value(json!({
        "createdBy": "user",
        "creationSource": "web",
        "id": id,
        "projectId": seed["projectId"],
        "title": format!("Thread {id}"),
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
        "runtimeMode": "full-access",
        "interactionMode": "default",
        "branch": null,
        "worktreePath": null,
        "activeProviderThreadId": null,
        "lineage": {"parentThreadId": null, "relationshipToParent": null, "rootThreadId": id},
        "forkedFrom": null,
        "createdAt": now,
        "updatedAt": now,
        "archivedAt": stamp("archived"),
        "settledOverride": null,
        "settledAt": null,
        "lastVisitedAt": null,
        "deletedAt": stamp("deleted"),
    }))
    .expect("a thread")
}

/// Takes the launches and the sends of the tasks, and answers as the step's
/// script says.
pub struct Stage {
    reads: Arc<TestReads>,
    /// The step under way, as recorded.
    pub step: Mutex<Value>,
    /// What was asked for, in the words of upstream's inputs.
    pub asked: Mutex<Vec<Value>>,
    /// While true, launches wait.
    pub holding: watch::Sender<bool>,
    /// How many launches were asked for.
    pub launched: watch::Sender<usize>,
    /// Where the account service takes the webhooks, while it does.
    pub hooks: Mutex<Option<String>>,
}

#[async_trait]
impl RelayHooks for Stage {
    async fn address(&self) -> Option<String> {
        self.hooks.lock().expect("the address").clone()
    }

    fn changes(&self) -> Option<watch::Receiver<()>> {
        None
    }

    async fn delivery(&self, _: &str, _: &[(String, String)]) -> Option<RelayedDelivery> {
        panic!("the route asks this")
    }
}

impl Stage {
    /// The recorded run and message of a send become part of its thread, with
    /// the turn item that tells a started turn from a waiting one.
    fn deliver(&self, message_id: &Value, started: bool) {
        let step = self.step.lock().expect("the step");
        let calls = step["calls"].as_array().expect("calls");
        let call = calls
            .iter()
            .find(|call| &call["send"]["messageId"] == message_id)
            .unwrap_or_else(|| panic!("upstream sent no {message_id}"));
        let message: talia_model::Message =
            serde_json::from_value(call["message"].clone()).expect("a recorded message");
        let mut threads = self.reads.threads.lock().expect("the threads");
        let records = threads
            .get_mut(&message.thread_id)
            .expect("a seeded thread");
        // A steer joins the run that is there.
        if call["run"].is_null() {
            let item = serde_json::from_value(call["item"].clone()).expect("a recorded item");
            records.turn_items.push(item);
            records.messages.push(message);
            return;
        }
        let run: talia_model::Run =
            serde_json::from_value(call["run"].clone()).expect("a recorded run");
        if started {
            let at = run.requested_at;
            let item = json!({
                "id": talia_model::derive::user_turn_item(&message.id),
                "threadId": run.thread_id,
                "runId": run.id,
                "nodeId": null,
                "providerThreadId": null,
                "providerTurnId": null,
                "nativeItemRef": null,
                "parentItemId": null,
                "ordinal": records.turn_items.len(),
                "status": "completed",
                "title": null,
                "startedAt": at,
                "completedAt": at,
                "updatedAt": at,
                "createdBy": message.created_by,
                "creationSource": message.creation_source,
                "type": "user_message",
                "messageId": message.id,
                "inputIntent": "turn_start",
                "text": message.text,
                "attachments": [],
            });
            let item = serde_json::from_value(item).expect("a turn item");
            records.turn_items.push(item);
        }
        records.runs.push(run);
        records.messages.push(message);
    }
}

#[async_trait]
impl CommandIntake for Stage {
    async fn dispatch(
        &self,
        command: ClientCommand,
        _session: &ClientSession,
    ) -> Result<Dispatched, DispatchError> {
        let mut asked = serde_json::to_value(&command).expect("a command");
        let object = asked.as_object_mut().expect("an object");
        object.remove("type");
        object.remove("dispatchMode");
        object.remove("explicitQueue");
        let mode = match object.remove("deliveryIntent") {
            Some(_) => "auto",
            None => "queue",
        };
        object.insert("mode".into(), mode.into());
        let message_id = asked["messageId"].clone();
        self.asked
            .lock()
            .expect("asked")
            .push(json!({ "send": asked }));
        let reply = self.step.lock().expect("the step")["send"].clone();
        if let Some(delivery) = reply["delivery"].as_str() {
            self.deliver(&message_id, delivery == "started");
            return Ok(Dispatched {
                sequence: 0,
                events: Vec::new(),
                replayed: false,
            });
        }
        let why = reply["error"].as_str().unwrap_or("No reply was planned.");
        Err(DispatchError::failed(
            &Command::from(command),
            talia_kernel::cause(why.to_owned()),
        ))
    }
}

#[async_trait]
impl ServerLaunches for Stage {
    async fn launch_for_server(&self, launch: ServerLaunch) -> Result<ThreadId, String> {
        let mut asked = serde_json::to_value(&launch.input).expect("an input");
        asked["createdBy"] = json!(launch.created_by);
        asked["titleRenamed"] = json!(true);
        asked["initialMessage"]["scheduledTaskId"] = json!(launch.scheduled_task_id);
        self.asked
            .lock()
            .expect("asked")
            .push(json!({ "launch": asked }));
        self.launched.send_modify(|count| *count += 1);
        let mut holding = self.holding.subscribe();
        holding.wait_for(|held| !held).await.expect("the stage");
        let reply = self.step.lock().expect("the step")["launch"].clone();
        if reply["hang"] == json!(true) {
            std::future::pending::<()>().await;
        }
        match reply["error"].as_str() {
            Some(error) => Err(error.to_owned()),
            None => Ok(
                ThreadId::new(reply["thread"].as_str().unwrap_or("thread-new"))
                    .expect("a thread id"),
            ),
        }
    }
}

/// The project of the threads that have none.
pub const SCRATCH: &str = "project-scratch";

#[async_trait]
impl ScratchFolders for Stage {
    async fn is_scratch_project(&self, project_id: &ProjectId) -> bool {
        project_id.as_str() == SCRATCH
    }

    async fn ensure_scratch(&self) -> Result<ProjectId, Cause> {
        panic!("no task makes the project")
    }

    async fn folder_for_thread(
        &self,
        _project_id: &ProjectId,
        _thread_id: &ThreadId,
        _text: &str,
    ) -> Result<Option<String>, Cause> {
        panic!("the launch makes the folder")
    }
}

/// Projects whose folder is no repository are named `project-plain…`; only
/// `project-plain-with-repositories` gets a task folder.
struct PlainFolders;

#[async_trait]
impl WorktreeLaunches for PlainFolders {
    async fn is_plain_folder(&self, project_id: &ProjectId) -> bool {
        project_id.as_str().starts_with("project-plain")
    }

    async fn has_task_folder(&self, project_id: &ProjectId) -> bool {
        project_id.as_str().ends_with("with-repositories")
    }

    async fn check(&self, _: &ProjectId, _: &WantedWorktree) -> Result<(), WorktreeRefusal> {
        panic!("the launch checks it")
    }

    async fn base_of_child(
        &self,
        _: &ProjectId,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<String, WorktreeRefusal> {
        panic!("no task is delegated")
    }

    fn hold(&self, _: &ThreadId) -> WorkspaceHold {
        panic!("the launch holds it")
    }

    fn fail(&self, _: &ThreadId, _: &str) {
        panic!("the launch fails it")
    }

    fn begin(&self, _: &ThreadId, _: &ProjectId, _: WantedWorktree) -> Arc<dyn WorktreeAttempt> {
        panic!("the launch makes it")
    }

    async fn run_setup_script(
        &self,
        _: &ThreadId,
        _: &ProjectId,
        _: &str,
        _: Option<ThreadId>,
    ) -> Result<(), Cause> {
        panic!("the launch runs it")
    }

    async fn rename_branch(&self, _: &str, _: &str, _: &str) -> Result<String, Cause> {
        panic!("the launch names it")
    }
}

/// The intake takes every command.
struct NoDispatcher;

#[async_trait]
impl Dispatcher for NoDispatcher {
    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        panic!("there is no orchestrator")
    }

    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        Err(DispatchError::failed(
            &command,
            talia_kernel::cause("there is no orchestrator"),
        ))
    }
}

/// One server's worth of tasks.
pub struct Bench {
    pub schedules: Schedules,
    pub store: Store,
    pub clock: ManualClock,
    pub reads: Arc<TestReads>,
    pub sink: FakeSink,
    pub stage: Arc<Stage>,
    _directory: TempDir,
}

impl Bench {
    pub async fn new(zone: &str, now_millis: i64) -> Self {
        let directory = TempDir::new().expect("a folder");
        let store = Store::open(Options::new(StateDir::new(directory.path())))
            .await
            .expect("a database");
        let clock = ManualClock::at(now_millis);
        let env = Arc::new(Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        });
        let reads = Arc::new(TestReads::default());
        let sink = FakeSink::default();
        let stage = Arc::new(Stage {
            reads: Arc::clone(&reads),
            step: Mutex::default(),
            asked: Mutex::default(),
            holding: watch::Sender::new(false),
            launched: watch::Sender::new(0),
            hooks: Mutex::default(),
        });
        let zone = Zone::named(zone).expect("a zone");
        let schedules = service(&store, env, &reads, &sink, &stage, zone);
        Self {
            schedules,
            store,
            clock,
            reads,
            sink,
            stage,
            _directory: directory,
        }
    }

    /// Another service over the same database, clock and world, as after a
    /// restart. The old one is gone.
    pub fn restarted(mut self) -> Self {
        let env = Arc::new(Env {
            clock: Arc::new(self.clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        });
        let zone = Zone::named("UTC").expect("a zone");
        self.schedules = service(&self.store, env, &self.reads, &self.sink, &self.stage, zone);
        self
    }

    pub fn add_thread(&self, thread: Thread) {
        let mut threads = self.reads.threads.lock().expect("the threads");
        threads.insert(thread.id.clone(), ThreadRecords::of(thread));
    }

    /// Writes rows as they were recorded, column by column.
    pub async fn insert(&self, table: &'static str, rows: &[Value]) {
        let rows = rows.to_vec();
        self.store
            .write(move |tx| {
                for row in &rows {
                    let row = row.as_object().expect("a row");
                    let names: Vec<&str> = row.keys().map(String::as_str).collect();
                    let marks = vec!["?"; names.len()].join(", ");
                    let values = row.values().map(|value| match value {
                        Value::Null => Column::Null,
                        Value::Number(number) => Column::Integer(number.as_i64().expect("a count")),
                        Value::String(text) => Column::Text(text.clone()),
                        other => panic!("no column holds {other}"),
                    });
                    let names = names.join(", ");
                    tx.execute(
                        &format!("INSERT INTO {table} ({names}) VALUES ({marks})"),
                        params_from_iter(values),
                    )?;
                }
                Ok::<_, talia_store::Error>(())
            })
            .await
            .expect("the inserts");
    }

    /// The whole of `scheduled_tasks`, by task id.
    pub async fn rows(&self) -> Vec<Map<String, Value>> {
        self.store
            .read(|conn| {
                let mut statement =
                    conn.prepare("SELECT * FROM scheduled_tasks ORDER BY task_id")?;
                let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
                let rows = statement.query_map([], |row| {
                    let mut object = Map::new();
                    for (index, name) in names.iter().enumerate() {
                        let value = match row.get::<_, Column>(index)? {
                            Column::Null => Value::Null,
                            Column::Integer(number) => number.into(),
                            Column::Text(text) => text.into(),
                            other => json!(format!("{other:?}")),
                        };
                        object.insert(name.clone(), value);
                    }
                    Ok(object)
                })?;
                Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .expect("the rows")
    }
}

fn service(
    store: &Store,
    env: Arc<Env>,
    reads: &Arc<TestReads>,
    sink: &FakeSink,
    stage: &Arc<Stage>,
    zone: Zone,
) -> Schedules {
    let ports = Ports {
        store: Need::ready(Arc::new(store.clone())),
        env: Need::ready(env),
        reads: Need::ready(Arc::clone(reads) as Arc<dyn Reads>),
        sink: Need::ready(Arc::new(sink.clone()) as Arc<dyn EventSink>),
        dispatcher: Need::ready(Arc::new(NoDispatcher) as Arc<dyn Dispatcher>),
        intake: Want::ready(Arc::clone(stage) as Arc<dyn CommandIntake>),
        launches: Want::ready(Arc::clone(stage) as Arc<dyn ServerLaunches>),
        settings: Want::absent(),
        projects: Want::absent(),
        outbox: Want::absent(),
        worktrees: Want::ready(Arc::new(PlainFolders) as Arc<dyn WorktreeLaunches>),
        scratch: Want::ready(Arc::clone(stage) as Arc<dyn ScratchFolders>),
        ceiling: Want::absent(),
        secrets: Want::absent(),
        relay: Want::ready(Arc::clone(stage) as Arc<dyn RelayHooks>),
        random: Arc::new(SeededRandom::from_number(7)),
    };
    Schedules::new(ports, zone)
}

/// The payload as the server hands it to a handler: decoded by upstream's
/// schema.
pub fn payload<T: serde::de::DeserializeOwned>(method: &str, input: &Value) -> T {
    let schema = talia_schema::schema(&format!("rpc:{method}:payload")).expect("a schema");
    let decoded = schema.decode(input).expect("a valid payload");
    serde_json::from_value(decoded).expect("the generated type")
}

/// Waits for the rows to become what upstream's are: what follows a run writes
/// them beside the test.
pub async fn settled(
    bench: &Bench,
    changes: &mut tokio::sync::watch::Receiver<()>,
    recorded: &Value,
) -> Result<(), String> {
    loop {
        let rows: Value = bench.rows().await.into();
        let Some(differs) = difference(&rows, recorded) else {
            return Ok(());
        };
        tokio::select! {
            changed = changes.changed() => changed.expect("the tasks"),
            () = tokio::time::sleep(Duration::from_secs(5)) => return Err(differs),
        }
    }
}

/// The first place where two answers differ, for a message one can read.
pub fn difference(ours: &Value, theirs: &Value) -> Option<String> {
    fn walk(path: &str, ours: &Value, theirs: &Value) -> Option<String> {
        match (ours, theirs) {
            (Value::Object(a), Value::Object(b)) => a.keys().chain(b.keys()).find_map(|key| {
                walk(
                    &format!("{path}.{key}"),
                    a.get(key).unwrap_or(&Value::Null),
                    b.get(key).unwrap_or(&Value::Null),
                )
            }),
            (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
                .iter()
                .zip(b)
                .enumerate()
                .find_map(|(index, (a, b))| walk(&format!("{path}[{index}]"), a, b)),
            _ => (ours != theirs).then(|| format!("at {path}: upstream {theirs}, talia {ours}")),
        }
    }
    walk("$", ours, theirs)
}
