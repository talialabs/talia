//! What the outbox hands out while delegated tasks are held back, against
//! upstream's on the same rows (`upstream/delegates.mjs`).

use serde_json::{Map, Value};
use talia_kernel::{DelegateFilter, Lane, Outbox};
use talia_store::rusqlite::{params_from_iter, types::Value as Sql};
use talia_store::{Query, WriteTx};

use crate::harness::{Harness, at, id};

const FIXTURE: &str = include_str!("../fixtures/delegates.json");

const COUNTS: &str = "SELECT effect_id || ' ' || status || ' ' || attempt_count \
    FROM orchestration_v2_effect_outbox ORDER BY effect_id";

fn put(tx: &WriteTx<'_>, table: &str, row: &Map<String, Value>) {
    let names: Vec<_> = row.keys().map(String::as_str).collect();
    let marks = vec!["?"; names.len()].join(", ");
    let values = row.values().map(|value| match value {
        Value::Null => Sql::Null,
        Value::Number(number) => Sql::Integer(number.as_i64().unwrap()),
        other => Sql::Text(other.as_str().unwrap().to_owned()),
    });
    let sql = format!(
        "INSERT INTO {table} ({}) VALUES ({marks})",
        names.join(", ")
    );
    tx.run(&sql, params_from_iter(values)).unwrap();
}

fn filter(recorded: &Value) -> DelegateFilter {
    match recorded {
        Value::String(name) if name == "none" => DelegateFilter::None,
        Value::String(_) => DelegateFilter::All,
        blocks => DelegateFilter::Blocked(
            blocks
                .as_array()
                .unwrap()
                .iter()
                .map(|block| {
                    let instance = id(block[0].as_str().unwrap());
                    (instance, block[1].as_str().map(str::to_owned))
                })
                .collect(),
        ),
    }
}

#[tokio::test]
async fn holds_back_the_delegated_tasks_upstream_holds_back() {
    let worlds: Vec<Value> = serde_json::from_str(FIXTURE).unwrap();
    for (number, world) in worlds.into_iter().enumerate() {
        let h = Harness::new().await;
        h.clock
            .set_millis(at("2026-12-22T10:00:00.000Z").epoch_millis())
            .await;
        let rows = world["rows"].as_array().unwrap().clone();
        h.store
            .write(move |tx| -> Result<(), talia_store::Error> {
                for row in &rows {
                    put(tx, row[0].as_str().unwrap(), row[1].as_object().unwrap());
                }
                Ok(())
            })
            .await
            .unwrap();
        for (index, step) in world["steps"].as_array().unwrap().iter().enumerate() {
            let what = format!("world {number}, step {index}: {step}");
            if step["op"] == "wait" {
                let (effect, worker) = (&step["effect"], &step["worker"]);
                let owned = h
                    .log
                    .set_resend_waiting(
                        effect.as_str().unwrap(),
                        worker.as_str().unwrap(),
                        step["waiting"].as_bool().unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(Value::from(owned), step["owned"], "{what}");
            } else {
                let filter = filter(&step["filter"]);
                let due = h.log.next_due_filtered(Lane::Turns, &filter).await.unwrap();
                let due = due.map(|due| due.to_string());
                assert_eq!(due.as_deref(), step["due"].as_str(), "{what}");
                if step["claim"] == true {
                    let claimed = h
                        .log
                        .claim_filtered(Lane::Turns, "worker:1", &filter)
                        .await
                        .unwrap()
                        .map(|claimed| claimed.effect.id);
                    assert_eq!(claimed.as_deref(), step["claimed"].as_str(), "{what}");
                }
            }
            assert_eq!(Value::from(h.column(COUNTS).await), step["after"], "{what}");
        }
    }
}
