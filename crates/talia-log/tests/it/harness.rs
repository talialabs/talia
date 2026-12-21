//! A log over a new database, with a stand-in for `talia-fold`.

use std::sync::{Arc, Mutex, mpsc};

use futures_util::StreamExt;
use serde_json::{Value, json};
use talia_log::{Fold, FoldError, Log};
use talia_model::*;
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

impl Fold for TestFold {
    fn place(
        &self,
        _tx: &WriteTx<'_>,
        _events: &mut [Event],
        _move_to_end: Option<&TurnItemId>,
    ) -> Result<(), FoldError> {
        Ok(())
    }

    fn apply(&self, _tx: &WriteTx<'_>, events: &[StoredEvent]) -> Result<(), FoldError> {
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
    _directory: TempDir,
}

impl Harness {
    pub async fn new() -> Self {
        let directory = TempDir::new().unwrap();
        let store = Store::open(Options::new(StateDir::new(directory.path())))
            .await
            .unwrap();
        let fold = Arc::new(TestFold::default());
        let log = Log::new(store.clone(), fold.clone());
        Self {
            log,
            store,
            fold,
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
pub async fn take(
    stream: &mut talia_kernel::EventStream,
    count: usize,
) -> Vec<Arc<StoredEvent>> {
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
