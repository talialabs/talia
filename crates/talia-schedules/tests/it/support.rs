//! A real database, a clock the test moves and threads the test writes down.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, ReadError, Reads, RecordFilter};
use talia_model::{RecordField, Thread, ThreadId, ThreadRecords, TurnItem, TurnItemId};
use talia_prims::{ManualClock, Zone};
use talia_schedules::{Ports, Schedules};
use talia_store::rusqlite::types::Value as Column;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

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
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }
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

/// One server's worth of tasks.
pub struct Bench {
    pub schedules: Schedules,
    pub store: Store,
    pub clock: ManualClock,
    pub reads: Arc<TestReads>,
    pub env: Arc<Env>,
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
        let ports = Ports {
            store: Need::ready(Arc::new(store.clone())),
            env: Need::ready(Arc::clone(&env)),
            reads: Need::ready(Arc::clone(&reads) as Arc<dyn Reads>),
            worktrees: Want::absent(),
            ceiling: Want::absent(),
        };
        let schedules = Schedules::new(ports, Zone::named(zone).expect("a zone"));
        Self {
            schedules,
            store,
            clock,
            reads,
            env,
            _directory: directory,
        }
    }

    pub fn add_thread(&self, thread: Thread) {
        let mut threads = self.reads.threads.lock().expect("the threads");
        threads.insert(thread.id.clone(), ThreadRecords::of(thread));
    }

    /// The whole of `scheduled_tasks`, by task id.
    pub async fn rows(&self) -> Vec<Map<String, Value>> {
        self.store
            .read(|conn| {
                let mut statement =
                    conn.prepare("SELECT * FROM scheduled_tasks ORDER BY task_id")?;
                let names: Vec<String> = statement
                    .column_names()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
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

/// The payload as the server hands it to a handler: decoded by upstream's
/// schema.
pub fn payload<T: serde::de::DeserializeOwned>(method: &str, input: &Value) -> T {
    let schema = talia_schema::schema(&format!("rpc:{method}:payload")).expect("a schema");
    let decoded = schema.decode(input).expect("a valid payload");
    serde_json::from_value(decoded).expect("the generated type")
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
