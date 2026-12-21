//! `subscribeThread` against what upstream's own sends for the same database
//! (`upstream/make-fixtures.mjs`): equal values in equal key order.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use serde_json::Value;
use talia_app::{RpcRequest, Streaming as _};
use talia_kernel::{
    CommandCommit, CommandReceipt, Committed, EventSink, EventStream, RejectedCommand, SinkError,
    Subscription, Write, Written,
};
use talia_model::{CommandId, StoredEvent, ThreadId};
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};
use talia_thread_stream::ThreadStream;
use tempfile::TempDir;

/// Serves the fixture's live events, one batch at a time, then ends.
struct Recorded(Vec<Arc<StoredEvent>>, Vec<usize>);

#[async_trait]
impl EventSink for Recorded {
    async fn commit_command(&self, _: CommandCommit) -> Result<Committed, SinkError> {
        unreachable!()
    }

    async fn commit_rejected(&self, _: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        unreachable!()
    }

    async fn write(&self, _: Write) -> Result<Written, SinkError> {
        unreachable!()
    }

    async fn receipt(&self, _: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        unreachable!()
    }

    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        unreachable!()
    }

    fn subscribe(&self, wanted: Subscription) -> EventStream {
        let events: Vec<_> = self
            .0
            .iter()
            .filter(|stored| stored.sequence > wanted.after_sequence)
            .cloned()
            .collect();
        let starts = self.1.clone();
        futures_util::stream::iter(events)
            .then(move |stored| {
                let new_batch = starts
                    .iter()
                    .any(|start| *start == stored.sequence as usize);
                async move {
                    // Longer than the coalescing window.
                    if new_batch {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    Ok(stored)
                }
            })
            .boxed()
    }
}

async fn database(rows: &Value) -> anyhow::Result<(TempDir, Store)> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let mut tables: Vec<(String, Vec<Vec<Sql>>)> = Vec::new();
    for (name, table) in rows.as_object().into_iter().flatten() {
        let rows = table
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                row.as_array()
                    .into_iter()
                    .flatten()
                    .map(|value| match value {
                        Value::Null => Sql::Null,
                        Value::String(text) => Sql::Text(text.clone()),
                        Value::Number(number) => match number.as_i64() {
                            Some(integer) => Sql::Integer(integer),
                            None => Sql::Real(number.as_f64().unwrap_or_default()),
                        },
                        other => Sql::Text(other.to_string()),
                    })
                    .collect()
            })
            .collect();
        tables.push((name.clone(), rows));
    }
    // Triggers keep the counts; upstream's own rows go in last and replace.
    tables.sort_by_key(|(name, _)| name.ends_with("_counts") || name.ends_with("_buckets"));
    store
        .write(move |tx| {
            for (name, rows) in tables {
                let Some((columns, rows)) = rows.split_first() else {
                    continue;
                };
                let columns: Vec<String> = columns
                    .iter()
                    .map(|column| match column {
                        Sql::Text(column) => column.clone(),
                        _ => String::new(),
                    })
                    .collect();
                let sql = format!(
                    "INSERT OR REPLACE INTO {name} ({}) VALUES ({})",
                    columns.join(", "),
                    vec!["?"; columns.len()].join(", ")
                );
                for row in rows {
                    tx.execute(&sql, params_from_iter(row))?;
                }
            }
            Ok::<_, talia_store::Error>(())
        })
        .await?;
    Ok((directory, store))
}

/// Where two values first differ.
fn difference(expected: &Value, actual: &Value, path: &str) -> Option<String> {
    match (expected, actual) {
        (Value::Object(left), Value::Object(right)) => {
            for (key, value) in left {
                let path = format!("{path}.{key}");
                let Some(other) = right.get(key) else {
                    return Some(format!("{path}: missing, expected {}", short(value)));
                };
                if let Some(found) = difference(value, other, &path) {
                    return Some(found);
                }
            }
            if let Some(extra) = right.keys().find(|key| !left.contains_key(*key)) {
                return Some(format!(
                    "{path}.{extra}: unexpected {}",
                    short(&right[extra])
                ));
            }
            (!left.keys().eq(right.keys())).then(|| {
                format!(
                    "{path}: key order {:?}, expected {:?}",
                    right.keys().collect::<Vec<_>>(),
                    left.keys().collect::<Vec<_>>()
                )
            })
        }
        (Value::Array(left), Value::Array(right)) => {
            for (index, (value, other)) in left.iter().zip(right).enumerate() {
                if let Some(found) = difference(value, other, &format!("{path}[{index}]")) {
                    return Some(found);
                }
            }
            (left.len() != right.len())
                .then(|| format!("{path}: {} entries, expected {}", right.len(), left.len()))
        }
        _ => (expected != actual)
            .then(|| format!("{path}: {}, expected {}", short(actual), short(expected))),
    }
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    text.chars().take(160).collect()
}

async fn check(name: &str, fixture: &str) -> anyhow::Result<()> {
    let fixture: Value = talia_json::from_str(fixture)?;
    let mut failures = Vec::new();
    let (_directory, store) = database(&fixture["rows"]).await?;
    let store = Arc::new(store);
    for case in fixture["cases"].as_array().into_iter().flatten() {
        let mut live = Vec::new();
        let mut batches = Vec::new();
        for stored in case["live"].as_array().into_iter().flatten() {
            let stored = StoredEvent {
                sequence: stored["sequence"].as_i64().unwrap_or_default(),
                command_id: None,
                event: serde_json::from_value(stored["event"].clone())?,
            };
            live.push(Arc::new(stored));
        }
        for batch in case["batches"].as_array().into_iter().flatten() {
            batches.extend(batch.as_u64().and_then(|start| usize::try_from(start).ok()));
        }
        let stream = ThreadStream::new(Arc::clone(&store), Arc::new(Recorded(live, batches)));
        let request = RpcRequest::local("orchestration.subscribeThread", case["input"].clone());
        let mut sent: Vec<Value> = Vec::new();
        let case_name = format!(
            "{name} {} {}",
            case["name"].as_str().unwrap_or_default(),
            case["input"]["threadId"].as_str().unwrap_or_default()
        );
        if let Err(error) = stream.run(request, &mut sent).await {
            failures.push(format!("{case_name}: {error}"));
            continue;
        }
        let expected = case["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| talia_json::from_str::<Value>(item.as_str().unwrap_or_default()))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(found) = difference(&Value::Array(expected), &Value::Array(sent), "items") {
            failures.push(format!("{case_name}: {found}"));
        }
    }
    store.close().await;
    anyhow::ensure!(failures.is_empty(), "\n{}", failures.join("\n"));
    Ok(())
}

macro_rules! fixtures {
    ($($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() -> anyhow::Result<()> {
                check(
                    stringify!($name),
                    include_str!(concat!("../fixtures/", stringify!($name), ".json")),
                )
                .await
            }
        )*
    };
}

fixtures!(
    acp_titled_multiselect,
    claude_auto_mode_unavailable,
    claude_compact_after_peer_turn,
    kiro_fork_from_turn,
    message_steering,
    queued_turn,
    stop_background_work_after_failed_turn,
    subagent_v2,
    syn_bulky,
    syn_long_turn,
    syn_many_turns,
    thread_rollback,
    todo_list,
    web_search,
);
