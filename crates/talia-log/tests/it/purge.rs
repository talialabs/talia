//! The purge against upstream's own (`tests/upstream/purge.mjs`): the same
//! rows, the same deletes in the same order, the same rows left.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_app::{Feature, Need, Phase, Registry, assemble};
use talia_kernel::testing::env;
use talia_kernel::{EffectRequest, EffectTable, Env, PendingEffect};
use talia_log::{Log, LogFeature};
use talia_model::{CommandId, ThreadId};
use talia_prims::ManualClock;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::rusqlite::{self, params_from_iter};
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const RECORDED: &str = include_str!("../upstream/expected/purge.json");

pub(crate) async fn store_with(rows: &Value) -> (Store, TempDir) {
    let directory = TempDir::new().unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())))
        .await
        .unwrap();
    insert(&store, rows).await;
    (store, directory)
}

pub(crate) async fn insert(store: &Store, rows: &Value) {
    let rows = rows.as_array().unwrap().clone();
    store
        .write(move |tx| -> Result<(), talia_store::Error> {
            for row in &rows {
                let (table, values) = (row[0].as_str().unwrap(), row[1].as_object().unwrap());
                let columns: Vec<&str> = values.keys().map(String::as_str).collect();
                let marks = vec!["?"; columns.len()].join(", ");
                let sql = format!(
                    "INSERT INTO {table} ({}) VALUES ({marks})",
                    columns.join(", ")
                );
                let values = values.values().map(|value| match value {
                    Value::Null => Sql::Null,
                    Value::String(text) => Sql::Text(text.clone()),
                    other => Sql::Integer(other.as_i64().unwrap()),
                });
                tx.execute(&sql, params_from_iter(values))?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

/// Every table's rows, as the recorder selects them.
pub(crate) async fn dump(store: &Store, tables: &Map<String, Value>) -> Map<String, Value> {
    let tables = tables.clone();
    store
        .read(move |conn| -> Result<_, talia_store::Error> {
            let mut state = Map::new();
            for (table, select) in &tables {
                let select = select.as_str().unwrap();
                let sql = format!("SELECT {select} FROM {table} ORDER BY rowid");
                let mut statement = conn.prepare(&sql)?;
                let columns = statement.column_count();
                let read = |row: &rusqlite::Row<'_>| {
                    (0..columns)
                        .map(|at| {
                            Ok(match row.get::<_, Sql>(at)? {
                                Sql::Text(text) => json!(text),
                                Sql::Integer(number) => json!(number),
                                _ => Value::Null,
                            })
                        })
                        .collect::<rusqlite::Result<Vec<_>>>()
                };
                let rows = statement.query_map([], read)?;
                let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
                state.insert(table.clone(), json!(rows));
            }
            Ok(state)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn deleted_threads_lose_what_upstream_takes_from_them() {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    let tables = recorded["tables"].as_object().unwrap();
    let (store, _directory) = store_with(&recorded["rows"]).await;
    let log = Log::new(store.clone(), env());
    let mut expected = recorded["before"].as_object().unwrap().clone();
    assert_eq!(dump(&store, tables).await, expected, "before any step");

    for (number, step) in recorded["steps"].as_array().unwrap().iter().enumerate() {
        if let Some(sql) = step["sql"].as_array() {
            let statement = sql[0].as_str().unwrap().to_owned();
            let values: Vec<String> = serde_json::from_value(sql[1].clone()).unwrap();
            store
                .write(move |tx| -> Result<(), talia_store::Error> {
                    tx.execute(&statement, params_from_iter(values))?;
                    Ok(())
                })
                .await
                .unwrap();
        } else if step["sweep"] == true {
            log.purge_deleted(None).await.unwrap();
        } else {
            let thread = ThreadId::new(step["purge"].as_str().unwrap()).unwrap();
            log.purge_deleted(Some(&thread)).await.unwrap();
        }
        expected.extend(step["changed"].as_object().unwrap().clone());
        let found = dump(&store, tables).await;
        for table in tables.keys() {
            assert_eq!(
                found[table],
                expected[table],
                "step {number} {step:.60}: {table}",
                step = step.to_string()
            );
        }
    }
}

async fn messages(store: &Store, thread: &'static str) -> i64 {
    store
        .read(move |conn| -> Result<i64, talia_store::Error> {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM orchestration_v2_projection_messages WHERE thread_id = ?1",
                [thread],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap()
}

/// What the recording says, in words: the fork and the child of a deleted
/// thread keep what they show.
#[tokio::test]
async fn a_fork_and_an_open_task_keep_what_they_show() {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    let (store, _directory) = store_with(&recorded["rows"]).await;
    let log = Log::new(store.clone(), env());
    log.purge_deleted(None).await.unwrap();
    // Shown by a live fork, by a fork of a deleted fork, and by a live
    // parent's running task.
    assert_eq!(messages(&store, "thread:source").await, 3);
    assert_eq!(messages(&store, "thread:chain").await, 1);
    assert_eq!(messages(&store, "thread:chain-middle").await, 1);
    assert_eq!(messages(&store, "thread:child").await, 1);
    // Nothing shows these.
    assert_eq!(messages(&store, "thread:plain").await, 0);
    assert_eq!(messages(&store, "thread:done").await, 0);
    assert_eq!(messages(&store, "thread:live").await, 1);
}

/// A damaged row stands for itself: the other deleted threads are purged, and a
/// thread that a damaged fork shows is not (upstream 8af222f42).
#[tokio::test]
async fn one_damaged_row_does_not_stop_the_purge() {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    let thread = |id: &str| {
        format!(
            "UPDATE orchestration_v2_projection_threads SET payload_json = ''
             WHERE thread_id = '{id}'"
        )
    };
    let none = "SELECT 1".to_owned();
    let event = "UPDATE orchestration_events SET payload_json = ''
        WHERE stream_id = 'thread:plain'";
    let effect = "UPDATE orchestration_v2_effect_outbox SET payload_json = ''";
    for (damage, plain, done) in [
        (none, 0, 0),
        (event.to_owned(), 0, 0),
        (effect.to_owned(), 0, 0),
        (thread("thread:plain"), 1, 0),
        (thread("thread:done"), 0, 1),
        (thread("thread:chain-middle"), 0, 0),
        (thread("thread:chain-leaf"), 0, 0),
    ] {
        let (store, _directory) = store_with(&recorded["rows"]).await;
        let sql = damage.clone();
        store
            .exclusive(move |conn| Ok::<_, talia_store::Error>(conn.execute_batch(&sql)?))
            .await
            .unwrap();
        let before = messages(&store, "thread:plain").await;
        let log = Log::new(store.clone(), env());
        assert!(log.purge_deleted(None).await.unwrap() > 0, "{damage}");
        assert_eq!(
            messages(&store, "thread:plain").await,
            plain * before,
            "{damage}"
        );
        assert_eq!(messages(&store, "thread:done").await, done, "{damage}");
        // A live fork of a deleted fork shows these.
        assert_eq!(messages(&store, "thread:chain").await, 1, "{damage}");
        assert_eq!(messages(&store, "thread:chain-middle").await, 1, "{damage}");
        assert_eq!(log.purge_deleted(None).await.unwrap(), 0, "{damage}");
    }
}

/// The store and the clock, for the feature, and what it registered.
pub(crate) struct Host {
    pub store: Store,
    pub env: Env,
    pub effects: Mutex<Option<Need<EffectTable>>>,
}

impl Feature for Host {
    fn name(&self) -> &'static str {
        "host"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<Env>(Arc::new(self.env.clone()));
        *self.effects.lock().unwrap() = Some(app.needs::<EffectTable>());
    }
}

#[tokio::test]
async fn the_feature_purges_on_request_and_by_itself() {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    let (store, _directory) = store_with(&recorded["rows"]).await;
    let clock = ManualClock::at(0);
    let host = Host {
        store: store.clone(),
        env: Env {
            clock: Arc::new(clock.clone()),
            uuids: env().uuids,
        },
        effects: Mutex::default(),
    };
    let app = assemble(&[&LogFeature, &host]).unwrap();

    let effects = host.effects.lock().unwrap().take().unwrap();
    let purge = effects.get().get("thread-content.purge").unwrap();
    let effect = PendingEffect {
        id: "effect:c:thread-content.purge".into(),
        command_id: CommandId::new("c").unwrap(),
        thread_id: ThreadId::new("thread:plain").unwrap(),
        request: EffectRequest::ThreadContentPurge,
        available_at: None,
    };
    purge
        .execute(&effect, true, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(messages(&store, "thread:plain").await, 0);
    assert_eq!(messages(&store, "thread:done").await, 1);

    let stop = CancellationToken::new();
    for (phase, _, hook) in &app.start {
        if *phase == Phase::Background {
            hook(stop.clone()).await.unwrap();
        }
    }
    // One for the log, one for the effects.
    while clock.sleepers() < 2 {
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_secs(60)).await;
    // It sleeps again once the sweep is done.
    while clock.sleepers() < 2 {
        tokio::task::yield_now().await;
    }
    assert_eq!(messages(&store, "thread:done").await, 0);
    assert_eq!(messages(&store, "thread:source").await, 3);
    stop.cancel();
}
