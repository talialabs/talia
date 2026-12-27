//! The limits that hold at the start of the server, against what upstream
//! answered for the same rows (`tests/upstream/limited.mjs`).

use serde_json::{Value, json};
use talia_launch_slots::limited;
use talia_model::Timestamp;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Error, Options, StateDir, Store};

fn sql(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Number(number) => match number.as_i64() {
            Some(whole) => Sql::Integer(whole),
            None => Sql::Real(number.as_f64().unwrap()),
        },
        Value::String(text) => Sql::Text(text.clone()),
        other => panic!("no database answers with {other}"),
    }
}

async fn load(store: &Store, tables: Value) {
    let write = store.write(move |tx| {
        for table in tables.as_array().unwrap() {
            let name = table["table"].as_str().unwrap();
            let columns: Vec<String> = serde_json::from_value(table["columns"].clone()).unwrap();
            let marks = vec!["?"; columns.len()].join(", ");
            let columns = columns.join(", ");
            let insert = format!("INSERT INTO {name} ({columns}) VALUES ({marks})");
            for row in table["rows"].as_array().unwrap() {
                let row = row.as_array().unwrap().iter().map(sql);
                tx.execute(&insert, params_from_iter(row))?;
            }
        }
        Ok::<_, Error>(())
    });
    write.await.unwrap();
}

#[tokio::test]
async fn the_limits_that_still_hold_are_upstreams() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/limited.json")).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let state = Options::new(StateDir::new(folder.path()));
    let store = Store::open(state).await.unwrap();
    load(&store, recorded["tables"].clone()).await;
    for answer in recorded["answers"].as_array().unwrap() {
        let now = Timestamp::from_epoch_millis(answer["now"].as_i64().unwrap()).unwrap();
        let found = store.read(move |conn| limited::limited(conn, now)).await;
        let found: Vec<Value> = { found.unwrap().into_iter() }
            .map(|(thread, limit)| {
                json!({
                    "thread": thread, "instance": limit.instance, "resetAt": limit.reset_at,
                    "model": limit.model, "at": limit.at.epoch_millis(),
                })
            })
            .collect();
        assert_eq!(json!(found), answer["limits"], "at {now}");
    }
}

async fn damage(store: &Store, sql: &'static str, thread: &str) {
    let thread = thread.to_owned();
    let write = store.write(move |tx| Ok::<_, Error>(tx.execute(sql, [thread])?));
    assert!(write.await.unwrap() > 0);
}

/// Upstream 3be75cfbc.
#[tokio::test]
async fn a_thread_that_cannot_be_read_does_not_hide_the_others() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/limited.json")).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let state = Options::new(StateDir::new(folder.path()));
    let store = Store::open(state).await.unwrap();
    load(&store, recorded["tables"].clone()).await;
    let answers = recorded["answers"].as_array().unwrap();
    let limits = |answer: &Value| answer["limits"].as_array().unwrap().len();
    let answer = answers.iter().max_by_key(|answer| limits(answer)).unwrap();
    assert!(limits(answer) > 1);
    let now = Timestamp::from_epoch_millis(answer["now"].as_i64().unwrap()).unwrap();
    let read = || async {
        let found = store.read(move |conn| limited::limited(conn, now)).await?;
        let threads = found.into_iter().map(|(thread, _)| thread.to_string());
        Ok::<Vec<String>, Error>(threads.collect())
    };
    let mut all = read().await.unwrap();

    let sql = "UPDATE orchestration_v2_projection_threads
        SET payload_json = json_set(payload_json, '$.settledOverride', 'from-a-newer-build')
        WHERE thread_id = ?1";
    let damaged = all.remove(0);
    damage(&store, sql, &damaged).await;
    assert_eq!(read().await.unwrap(), all);

    // A value beside the thread's own that is not what it should be.
    let sql = "UPDATE orchestration_v2_projection_runs
        SET payload_json = json_remove(payload_json, '$.modelSelection') WHERE thread_id = ?1";
    let damaged = all.remove(0);
    damage(&store, sql, &damaged).await;
    assert_eq!(read().await.unwrap(), all);

    // No JSON at all: nothing is found, and that does not stop the start. Not
    // of a thread with a cancelled run: upstream's index of the last executed
    // run refuses to store one without JSON.
    let sql = "UPDATE orchestration_v2_projection_runs SET payload_json = '' WHERE thread_id = ?1";
    damage(&store, sql, &all[0]).await;
    read().await.unwrap_err();
    let found = store.read(move |conn| limited::limited_at_start(conn, now));
    assert!(found.await.unwrap().is_empty());
}
