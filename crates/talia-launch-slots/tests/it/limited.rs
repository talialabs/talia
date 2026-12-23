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
