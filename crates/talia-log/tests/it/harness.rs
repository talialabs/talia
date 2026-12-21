//! A log over a new database, with a stand-in for `talia-fold`.

use std::sync::{Arc, Mutex, mpsc};

use futures_util::StreamExt;
use serde_json::{Value, json};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{CommandCommit, EffectRequest, Env, PendingEffect};
use talia_log::{FoldError, Log, ReadTables};
use talia_model::*;
use talia_prims::ManualClock;
use talia_store::{Options, StateDir, Store, WriteTx};
use tempfile::TempDir;

/// Records what it was given and writes no read table. It can be told to fail,
/// and to hold the writer while it applies.
#[derive(Default)]
pub struct TestFold {
    pub applied: Mutex<Vec<i64>>,
    pub fail: Mutex<bool>,
    gate: Mutex<Option<Gate>>,
}

type Gate = (mpsc::Sender<()>, mpsc::Receiver<()>);

impl TestFold {
    /// The next `apply` says so on the first channel and waits for the second.
    pub fn hold_next(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, has_entered) = mpsc::channel();
        let (release, released) = mpsc::channel();
        *self.gate.lock().unwrap() = Some((entered, released));
        (has_entered, release)
    }
}

impl ReadTables for TestFold {
    fn place(
        &self,
        _tx: &WriteTx<'_>,
        _events: &mut [Event],
        _move_to_end: Option<&TurnItemId>,
    ) -> Result<(), FoldError> {
        Ok(())
    }

    fn apply(
        &self,
        _tx: &WriteTx<'_>,
        events: &[StoredEvent],
        _now: Timestamp,
    ) -> Result<(), FoldError> {
        if *self.fail.lock().unwrap() {
            return Err("the fold was told to fail".into());
        }
        if let Some((entered, release)) = self.gate.lock().unwrap().take() {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        let mut applied = self.applied.lock().unwrap();
        applied.extend(events.iter().map(|stored| stored.sequence));
        Ok(())
    }
}

pub struct Harness {
    pub log: Log,
    pub store: Store,
    pub fold: Arc<TestFold>,
    /// Stands at the Unix epoch until a test moves it.
    pub clock: ManualClock,
    _directory: TempDir,
}

impl Harness {
    pub async fn new() -> Self {
        let fold = Arc::new(TestFold::default());
        let mut harness = Self::with_tables(fold.clone()).await;
        harness.fold = fold;
        harness
    }

    /// With other read tables than [`TestFold`], whose `fold` is then unused.
    pub async fn with_tables(tables: Arc<dyn ReadTables>) -> Self {
        let directory = TempDir::new().unwrap();
        let store = Store::open(Options::new(StateDir::new(directory.path())))
            .await
            .unwrap();
        let clock = ManualClock::at(0);
        let env = Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        };
        let log = Log::with_tables(store.clone(), env, tables);
        Self {
            log,
            store,
            fold: Arc::default(),
            clock,
            _directory: directory,
        }
    }

    /// The first column of every row, as text.
    pub async fn column(&self, sql: &'static str) -> Vec<String> {
        self.store
            .read(move |conn| -> Result<Vec<String>, talia_store::Error> {
                let mut statement = conn.prepare(sql)?;
                let rows = statement.query_map([], |row| {
                    let value: talia_store::rusqlite::types::Value = row.get(0)?;
                    Ok(match value {
                        talia_store::rusqlite::types::Value::Null => "NULL".to_owned(),
                        talia_store::rusqlite::types::Value::Integer(n) => n.to_string(),
                        talia_store::rusqlite::types::Value::Real(n) => n.to_string(),
                        talia_store::rusqlite::types::Value::Text(text) => text,
                        talia_store::rusqlite::types::Value::Blob(_) => "BLOB".to_owned(),
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
            .unwrap()
    }
}

pub fn event(value: Value) -> Event {
    serde_json::from_value(value).unwrap()
}

/// A small event of `thread`: `n` tells it apart.
pub fn note(thread: &str, n: u32) -> Event {
    event(json!({
        "id": format!("event:{thread}:{n}"),
        "threadId": thread,
        "runId": "run:1",
        "occurredAt": "2026-12-21T10:00:00.000Z",
        "type": "run.output-submitted",
        "payload": {"runId": "run:1", "output": {"value": n, "submittedAt": "x"}},
    }))
}

/// Takes the next `count` events and checks that no other one is waiting.
pub async fn take(stream: &mut talia_kernel::EventStream, count: usize) -> Vec<Arc<StoredEvent>> {
    let mut taken = Vec::new();
    for _ in 0..count {
        taken.push(stream.next().await.unwrap().unwrap());
    }
    taken
}

/// Whether the stream has nothing to give right now.
pub fn is_waiting(stream: &mut talia_kernel::EventStream) -> bool {
    futures_util::FutureExt::now_or_never(stream.next()).is_none()
}

pub fn ids(events: &[Arc<StoredEvent>]) -> Vec<String> {
    events.iter().map(|e| e.event.id.to_string()).collect()
}

pub fn id<T: serde::de::DeserializeOwned>(text: &str) -> T {
    serde_json::from_value(Value::from(text)).unwrap()
}

pub fn at(text: &str) -> Timestamp {
    Timestamp::parse(text).unwrap()
}

/// A command for `thread` that writes these events.
pub fn commit(command: &str, thread: &str, events: Vec<Event>) -> CommandCommit {
    CommandCommit {
        command_id: id(command),
        thread_id: id(thread),
        command_type: "thread.visit",
        accepted_at: at("2026-12-21T10:00:01.000Z"),
        events,
        effects: Vec::new(),
        cancel_effects: None,
        delegated_completion_only_run: None,
    }
}

pub fn effect(
    effect_id: &str,
    command: &str,
    thread: &str,
    request: EffectRequest,
) -> PendingEffect {
    PendingEffect {
        id: effect_id.to_owned(),
        command_id: id(command),
        thread_id: id(thread),
        request,
        available_at: None,
    }
}

pub fn turn_start(effect_id: &str, thread: &str) -> PendingEffect {
    effect(
        effect_id,
        "command:x",
        thread,
        EffectRequest::TurnStart {
            run_id: id("run:1"),
        },
    )
}
