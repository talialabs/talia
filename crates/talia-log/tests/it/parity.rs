//! The scenario of `upstream/scenario.mjs`, run through this sink and outbox,
//! against what upstream's did (`upstream/record.mjs`).
//!
//! Before each step the read-table rows upstream held are put into the
//! database, so that only the sink and the outbox are compared. Turn items get
//! their positions from the real fold.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_kernel::{
    CancelEffects, CommandCommit, EffectRequest, EventSink, Guard, Lane, Outbox, PendingEffect,
    ReceiptStatus, RejectedCommand, Write,
};
use talia_log::{FoldError, ReadTables, Tables};
use talia_model::*;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Query, WriteTx, rusqlite};

use crate::harness::{Harness, at, id};
use crate::records::typed;

const FIXTURE: &str = include_str!("../fixtures/sink.json");

/// The tables a commit writes, with the columns that tell their rows apart.
const WRITTEN: [(&str, &[&str]); 4] = [
    ("orchestration_events", &["sequence"]),
    ("orchestration_command_receipts", &["command_id"]),
    ("orchestration_v2_effect_outbox", &["effect_id"]),
    (
        "orchestration_v2_turn_item_positions",
        &["thread_id", "turn_item_id"],
    ),
];

struct PlaceOnly;

impl ReadTables for PlaceOnly {
    fn place(
        &self,
        tx: &WriteTx<'_>,
        events: &mut [Event],
        move_to_end: Option<&TurnItemId>,
    ) -> Result<(), FoldError> {
        Tables.place(tx, events, move_to_end)
    }

    fn apply(
        &self,
        _tx: &WriteTx<'_>,
        _events: &[StoredEvent],
        _now: Timestamp,
    ) -> Result<(), FoldError> {
        Ok(())
    }
}

fn text<'a>(step: &'a Value, key: &str) -> &'a str {
    step[key].as_str().unwrap()
}

fn kept(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

fn events(step: &Value) -> Vec<Event> {
    step.get("events")
        .map_or_else(Vec::new, |events| typed(events))
}

fn effects(step: &Value) -> Vec<PendingEffect> {
    let Some(effects) = step.get("effects") else {
        return Vec::new();
    };
    effects
        .as_array()
        .unwrap()
        .iter()
        .map(|effect| PendingEffect {
            id: text(effect, "id").to_owned(),
            command_id: id(text(effect, "commandId")),
            thread_id: id(text(effect, "threadId")),
            request: typed::<EffectRequest>(&effect["request"]),
            available_at: None,
        })
        .collect()
}

fn cancel(step: &Value) -> Option<CancelEffects> {
    let cancel = step.get("cancel")?;
    let kinds: Vec<String> = typed(&cancel["effectTypes"]);
    Some(CancelEffects {
        thread_ids: Vec::new(),
        kinds: kinds.iter().map(|kind| kept(kind)).collect(),
        reason: text(cancel, "reason").to_owned(),
    })
}

fn status(status: ReceiptStatus) -> &'static str {
    match status {
        ReceiptStatus::Accepted => "accepted",
        ReceiptStatus::Rejected => "rejected",
    }
}

fn sequences(events: &[Arc<StoredEvent>]) -> Vec<i64> {
    events.iter().map(|event| event.sequence).collect()
}

fn lane(name: &str) -> Lane {
    match name {
        "control" => Lane::Control,
        "turns" => Lane::Turns,
        "titles" => Lane::Titles,
        _ => Lane::Housekeeping,
    }
}

fn guard(step: &Value) -> Guard {
    match text(step, "op") {
        "writeIfRunCurrent" => Guard::RunCurrent {
            thread_id: id(text(step, "threadId")),
            run_id: id(text(step, "runId")),
            attempt_id: id(text(step, "attemptId")),
            status: typed(&step["status"]),
            unless_interrupt_requested: step
                .get("unlessInterrupt")
                .map(|wanted| (id(text(wanted, "requestId")), id(text(wanted, "resultId")))),
        },
        "writeIfProviderThreadOwner" => Guard::ProviderThreadOwner {
            provider_thread_id: id(text(step, "providerThreadId")),
            run_id: id(text(step, "runId")),
            attempt_id: id(text(step, "attemptId")),
            last_run_ordinal: step["lastRunOrdinal"].as_u64().unwrap(),
        },
        "writeIfUnchanged" => {
            let expected = &step["expected"];
            match text(step, "type") {
                "provider-thread.updated" => {
                    Guard::ProviderThreadUnchanged(Box::new(typed(expected)))
                }
                "turn-item.updated" => Guard::TurnItemUnchanged(Box::new(typed(expected))),
                _ => Guard::SubagentUnchanged(Box::new(typed(expected))),
            }
        }
        _ => step["onlyIf"]
            .as_bool()
            .map_or(Guard::None, |holds| Guard::OnlyIf(Box::new(move || holds))),
    }
}

/// Runs one step and describes its result as record.mjs does.
async fn run(h: &Harness, step: &Value) -> Value {
    let log = &h.log;
    let op = text(step, "op");
    let flag = |key: &str| step[key].as_bool().unwrap_or(false);
    let worker = || text(step, "worker");
    match op {
        "commit" => {
            let committed = log
                .commit_command(CommandCommit {
                    command_id: id(text(step, "commandId")),
                    thread_id: id(text(step, "threadId")),
                    command_type: kept(text(step, "commandType")),
                    accepted_at: at(text(step, "at")),
                    events: events(step),
                    effects: effects(step),
                    cancel_effects: cancel(step),
                    delegated_completion_only_run: step["delegatedRun"].as_str().map(id),
                })
                .await
                .unwrap();
            json!({
                "committed": committed.committed,
                "status": status(committed.receipt.status),
                "sequences": sequences(&committed.events),
                "cancelled": committed.cancelled_effects,
            })
        }
        "reject" => {
            let receipt = log
                .commit_rejected(RejectedCommand {
                    command_id: id(text(step, "commandId")),
                    thread_id: id(text(step, "threadId")),
                    command_type: kept(text(step, "commandType")),
                    rejected_at: at(text(step, "at")),
                    error: text(step, "error").to_owned(),
                })
                .await
                .unwrap();
            json!({"status": status(receipt.status)})
        }
        "write" | "writeIfRunCurrent" | "writeIfProviderThreadOwner" | "writeIfUnchanged" => {
            let written = log
                .write(Write {
                    events: events(step),
                    effects: effects(step),
                    cancel_effects: cancel(step),
                    command_id: step["commandId"].as_str().map(id),
                    guard: guard(step),
                    unless_native_thread_owned: step
                        .get("unlessNativeThreadOwned")
                        .map(|thread| Box::new(typed(thread))),
                    guard_pending_request_cancellations: flag("guardCancellations"),
                    keep_stored_context_usage: flag("keepContextUsage"),
                    delegated_completion_only: flag("delegatedOnly"),
                    skip_unchanged_node: flag("skipUnchangedNode"),
                    move_turn_item_to_end: step["moveTurnItemToEnd"].as_str().map(id),
                })
                .await
                .unwrap();
            let sequences = sequences(&written.events);
            if op == "write" {
                json!({"sequences": sequences})
            } else {
                json!({"committed": written.committed, "sequences": sequences})
            }
        }
        "claim" => {
            let claimed = log
                .claim_next(lane(text(step, "lane")), worker())
                .await
                .unwrap();
            claimed.map_or_else(
                || json!({"claimed": null}),
                |claimed| json!({"claimed": claimed.effect.id, "attempt": claimed.attempt}),
            )
        }
        "succeed" => {
            let owned = log.succeed(text(step, "id"), worker()).await.unwrap();
            json!({"owned": owned})
        }
        "retry" => {
            let delay = step["delayMs"].as_u64().unwrap();
            let owned = log
                .retry(text(step, "id"), worker(), text(step, "error"), delay)
                .await
                .unwrap();
            json!({"owned": owned})
        }
        "fail" => {
            let owned = log
                .fail(text(step, "id"), worker(), text(step, "error"))
                .await
                .unwrap();
            json!({"owned": owned})
        }
        "reconcile" => {
            let (requeued, cancelled) = log.reconcile_after_process_loss().await.unwrap();
            json!({"requeued": requeued, "cancelled": cancelled})
        }
        other => panic!("unknown step {other}"),
    }
}

fn row_key(row: &Map<String, Value>, key: &[&str]) -> String {
    key.iter()
        .map(|column| match &row[*column] {
            Value::Number(number) => format!("{:020}", number.as_u64().unwrap()),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn table(h: &Harness, name: &'static str) -> Vec<Map<String, Value>> {
    h.store
        .read(move |conn| -> Result<_, talia_store::Error> {
            let mut statement = conn.prepare(&format!("SELECT * FROM {name}"))?;
            let columns: Vec<String> = statement
                .column_names()
                .into_iter()
                .map(str::to_owned)
                .collect();
            let rows = statement.query_map([], |row| {
                let mut object = Map::new();
                for (index, column) in columns.iter().enumerate() {
                    let value = match row.get::<_, Sql>(index)? {
                        Sql::Null => Value::Null,
                        Sql::Integer(number) => Value::from(number),
                        Sql::Text(text) => Value::from(text),
                        Sql::Real(number) => Value::from(number),
                        Sql::Blob(_) => Value::from("BLOB"),
                    };
                    object.insert(column.clone(), value);
                }
                Ok(object)
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .unwrap()
}

/// Puts upstream's read-table rows into the database.
async fn put(h: &Harness, changed: &Value) {
    let changed = changed.clone();
    h.store
        .write(move |tx| -> Result<(), talia_store::Error> {
            for (name, rows) in changed.as_object().unwrap() {
                for row in rows.as_array().unwrap() {
                    let row = row.as_object().unwrap();
                    let columns: Vec<&str> = row.keys().map(String::as_str).collect();
                    let marks = vec!["?"; columns.len()].join(", ");
                    let values = row.values().map(|value| match value {
                        Value::Null => Sql::Null,
                        Value::String(text) => Sql::Text(text.clone()),
                        other => Sql::Integer(other.as_i64().unwrap()),
                    });
                    tx.run(
                        &format!(
                            "INSERT OR REPLACE INTO {name} ({}) VALUES ({marks})",
                            columns.join(", ")
                        ),
                        rusqlite::params_from_iter(values),
                    )?;
                }
            }
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn the_scenario_leaves_the_rows_upstream_leaves() {
    let steps: Vec<Value> = serde_json::from_str(FIXTURE).unwrap();
    let h = Harness::with_tables(Arc::new(PlaceOnly)).await;
    let mut expected: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for (index, entry) in steps.iter().enumerate() {
        let step = &entry["step"];
        let what = format!("step {index} ({})", step["op"]);
        h.clock
            .set_millis(at(text(step, "at")).epoch_millis())
            .await;

        assert_eq!(run(&h, step).await, entry["result"], "{what}");

        for (name, key) in WRITTEN {
            let rows = expected.entry(name).or_default();
            let changed = entry["written"].get(name).and_then(Value::as_array);
            for row in changed.into_iter().flatten() {
                rows.insert(row_key(row.as_object().unwrap(), key), row.clone());
            }
            let actual: BTreeMap<String, Value> = table(&h, name)
                .await
                .into_iter()
                .map(|row| (row_key(&row, key), Value::Object(row)))
                .collect();
            if &actual != rows {
                for (key, row) in rows.iter() {
                    let ours = actual.get(key);
                    if ours != Some(row) {
                        for (column, value) in row.as_object().unwrap() {
                            let mine = ours.and_then(|ours| ours.get(column));
                            if mine != Some(value) {
                                let a = value.to_string();
                                let b = mine.map(Value::to_string).unwrap_or_default();
                                let from =
                                    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
                                let show = |t: &str| {
                                    t.chars()
                                        .skip(from.saturating_sub(60))
                                        .take(200)
                                        .collect::<String>()
                                };
                                panic!(
                                    "{what}: {name} {key} {column}\nupstream {}\ntalia    {}",
                                    show(&a),
                                    show(&b)
                                );
                            }
                        }
                    }
                }
                panic!(
                    "{what}: {name} has rows upstream has not: {:?}",
                    actual.keys()
                );
            }
        }
        put(&h, &entry["changed"]).await;
    }
    assert!(steps.len() > 50);
}
