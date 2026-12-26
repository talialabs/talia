//! Both folds against what upstream's own code wrote for the same events
//! (`upstream/make-fixtures.mjs`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_contracts::stored;
use talia_fold::{MemoryOverlay, apply, place};
use talia_kernel::Overlay;
use talia_model::{Event, EventBody, StoredEvent, ThreadId, ThreadRecords, Timestamp, TurnItemId};
use talia_store::{Options, StateDir, Store};

use crate::dump::dump;

#[derive(Deserialize)]
struct Fixture {
    writes: Vec<Write>,
    /// Every row, record and vocabulary, once; the states name them by index.
    strings: Vec<String>,
}

/// One transaction of upstream's sink, and the state after it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Write {
    events: Vec<Value>,
    move_turn_item_to_end: Option<String>,
    sequences: Vec<i64>,
    /// The position upstream gave each turn item of the write.
    ordinals: Vec<u64>,
    /// The projection tables the write changed, whole.
    tables: BTreeMap<String, Vec<usize>>,
    search: BTreeMap<String, usize>,
    /// Upstream's in-memory fold of the threads the write touched.
    records: BTreeMap<String, BTreeMap<String, Value>>,
}

fn load(name: &str) -> Fixture {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn stored_form<T: Serialize>(record: &T) -> String {
    stored::with(|| talia_json::to_string(record)).unwrap()
}

fn list<T: Serialize>(records: &[T]) -> Vec<String> {
    records.iter().map(stored_form).collect()
}

fn lists(records: &ThreadRecords) -> BTreeMap<&'static str, Vec<String>> {
    let mut lists = BTreeMap::from([
        ("thread", vec![stored_form(&records.thread)]),
        ("runs", list(&records.runs)),
        ("attempts", list(&records.attempts)),
        ("nodes", list(&records.nodes)),
        ("subagents", list(&records.subagents)),
        ("providerSessions", list(&records.provider_sessions)),
        ("providerThreads", list(&records.provider_threads)),
        ("providerTurns", list(&records.provider_turns)),
        ("runtimeRequests", list(&records.runtime_requests)),
        ("messages", list(&records.messages)),
        ("plans", list(&records.plans)),
        ("turnItems", list(&records.turn_items)),
        ("checkpointScopes", list(&records.checkpoint_scopes)),
        ("checkpoints", list(&records.checkpoints)),
        ("contextHandoffs", list(&records.context_handoffs)),
        ("contextTransfers", list(&records.context_transfers)),
    ]);
    lists.retain(|_, values| !values.is_empty());
    lists
}

async fn check(name: &str) {
    let fixture = load(name);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())))
        .await
        .unwrap();
    let now = Timestamp::parse("2026-03-01T12:00:00.000Z").unwrap();
    let text = |index: &usize| fixture.strings[*index].as_str();

    let mut tables: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let mut records: BTreeMap<ThreadId, ThreadRecords> = BTreeMap::new();
    for (number, write) in fixture.writes.iter().enumerate() {
        let at = format!("{name} write {number}");
        let mut events: Vec<Event> = write
            .events
            .iter()
            .map(|event| Event::deserialize(event).unwrap())
            .collect();
        let move_to_end = write
            .move_turn_item_to_end
            .as_deref()
            .map(|id| TurnItemId::new(id).unwrap());
        let sequences = write.sequences.clone();
        let committed = store
            .write(move |tx| -> anyhow::Result<Vec<StoredEvent>> {
                place(tx, &mut events, move_to_end.as_ref())?;
                let committed: Vec<StoredEvent> = events
                    .into_iter()
                    .zip(sequences)
                    .map(|(event, sequence)| StoredEvent {
                        sequence,
                        command_id: None,
                        event,
                    })
                    .collect();
                apply(tx, &committed, now)?;
                Ok(committed)
            })
            .await
            .unwrap_or_else(|error| panic!("{at}: {error:#}"));

        let ordinals: Vec<u64> = committed
            .iter()
            .filter_map(|stored| match &stored.event.body {
                EventBody::TurnItemUpdated(item) => {
                    serde_json::to_value(item).unwrap()["ordinal"].as_u64()
                }
                _ => None,
            })
            .collect();
        assert_eq!(ordinals, write.ordinals, "{at}: positions");

        for (table, rows) in &write.tables {
            tables.insert(table.clone(), rows.iter().map(text).collect());
        }
        tables.retain(|_, rows| !rows.is_empty());
        let state = dump(&store).await;
        let written = state["tables"].as_object().unwrap();
        let mut names: Vec<&str> = written
            .keys()
            .map(String::as_str)
            .filter(|table| {
                table.starts_with("orchestration_v2_") || *table == "pending_settle_scripts"
            })
            .chain(tables.keys().map(String::as_str))
            .collect();
        names.sort_unstable();
        names.dedup();
        for table in names {
            let actual: Vec<&str> = written
                .get(table)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|row| row.as_str().unwrap())
                .collect();
            let expected = tables.get(table).cloned().unwrap_or_default();
            for (row, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!(actual, expected, "{at}: {table} row {row}");
            }
            assert_eq!(actual.len(), expected.len(), "{at}: rows of {table}");
        }

        let words: BTreeMap<&str, String> = state["search"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(index, words)| {
                let words = words.as_array().unwrap();
                let words: Vec<&str> = words.iter().map(|word| word.as_str().unwrap()).collect();
                (index.as_str(), words.join("\n"))
            })
            .collect();
        let expected: BTreeMap<&str, String> = write
            .search
            .iter()
            .map(|(index, words)| (index.as_str(), text(words).to_owned()))
            .collect();
        assert_eq!(words, expected, "{at}: search words");

        for StoredEvent { event, .. } in &committed {
            if let EventBody::ThreadCreated(thread) = &event.body {
                records
                    .entry(event.thread_id.clone())
                    .or_insert_with(|| ThreadRecords::of((**thread).clone()));
            }
            if let Some(records) = records.get_mut(&event.thread_id) {
                MemoryOverlay.apply(records, std::slice::from_ref(event));
            }
        }
        for (thread, expected) in &write.records {
            let actual = lists(&records[&ThreadId::new(thread.as_str()).unwrap()]);
            let expected: BTreeMap<&str, Vec<String>> = expected
                .iter()
                .map(|(list, indexes)| {
                    let indexes = match indexes {
                        Value::Array(indexes) => indexes.clone(),
                        index => vec![index.clone()],
                    };
                    let values = indexes
                        .iter()
                        .map(|index| fixture.strings[index.as_u64().unwrap() as usize].clone())
                        .collect();
                    (list.as_str(), values)
                })
                .collect();
            assert_eq!(actual, expected, "{at}: records of {thread}");
        }
    }
}

#[tokio::test]
async fn an_ordinary_conversation() {
    check("conversation").await;
}

#[tokio::test]
async fn late_and_repeated_updates() {
    check("late-and-repeated").await;
}

#[tokio::test]
async fn tools_that_end() {
    check("ended").await;
}

#[tokio::test]
async fn turn_item_positions() {
    check("positions").await;
}

#[tokio::test]
async fn which_tool_output_stays_inline() {
    check("inline-output").await;
}

#[tokio::test]
async fn search_text() {
    check("search").await;
}

#[tokio::test]
async fn thread_events() {
    check("threads").await;
}

#[tokio::test]
async fn tasks_plans_checkpoints_and_transfers() {
    check("work").await;
}

#[tokio::test]
async fn events_that_name_only_what_changes() {
    check("named-changes").await;
}
