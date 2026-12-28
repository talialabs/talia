//! `thread_attachment_ids` against upstream's `getThreadAttachmentIds` on the
//! same rows, as `talia-log/tests/upstream/purge.mjs` recorded them.

use anyhow::Result;
use serde_json::{Value, json};
use talia_kernel::Reads;
use talia_model::ThreadId;
use talia_reads::SqlReads;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};

const RECORDED: &str = include_str!("../../../talia-log/tests/upstream/expected/purge.json");

const INSERT: &str = "INSERT INTO orchestration_v2_projection_turn_items
    (turn_item_id, thread_id, ordinal, type, status, updated_at, payload_json)
    VALUES (?1, 'thread:1', 1, 'user_input_request', 'completed', '', ?2)";

#[tokio::test]
async fn a_thread_names_the_files_upstream_finds_for_it() -> Result<()> {
    let recorded: Value = serde_json::from_str(RECORDED)?;
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let rows = recorded["rows"].as_array().cloned().unwrap_or_default();
    store
        .write(move |tx| -> Result<(), talia_store::Error> {
            for row in &rows {
                let (table, values) = (row[0].as_str().unwrap_or_default(), &row[1]);
                let values = values.as_object().cloned().unwrap_or_default();
                let columns: Vec<&str> = values.keys().map(String::as_str).collect();
                let marks = vec!["?"; columns.len()].join(", ");
                let names = columns.join(", ");
                let sql = format!("INSERT INTO {table} ({names}) VALUES ({marks})");
                let values = values.values().map(|value| match value {
                    Value::String(text) => Sql::Text(text.clone()),
                    other => other.as_i64().map_or(Sql::Null, Sql::Integer),
                });
                tx.execute(&sql, params_from_iter(values))?;
            }
            Ok(())
        })
        .await?;
    let reads = SqlReads::new(store);

    let threads = recorded["files"].as_object().cloned().unwrap_or_default();
    assert!(threads.len() > 15, "the recording has its threads");
    for (thread, expected) in &threads {
        let thread = ThreadId::new(thread.as_str())?;
        for (at, include_shown) in [false, true].into_iter().enumerate() {
            let found = reads.thread_attachment_ids(&thread, include_shown).await?;
            let expected: Vec<String> = serde_json::from_value(expected[at].clone())?;
            assert_eq!(found, expected, "{thread}, shown included: {include_shown}");
        }
    }
    Ok(())
}

/// Muse takes 500 characters: the driver keeps a longer answer in a file, and
/// deleting the thread has to find it.
#[tokio::test]
async fn a_long_answer_to_muse_is_among_the_threads_files() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let request = |driver: &str| format!("runtime-request:provider:{driver}:one");
    let item = |driver: &str| {
        let answers = json!({"long": "a".repeat(501), "short": "a".repeat(500)});
        let answer = json!({"answers": answers, "attachmentsByQuestionId": {}});
        json!({"requestId": request(driver), "questionAnswer": answer}).to_string()
    };
    let items = [("one", item("muse")), ("two", item("codex"))];
    store
        .write(move |tx| -> Result<(), talia_store::Error> {
            for (id, payload) in &items {
                tx.execute(INSERT, [id, payload.as_str()])?;
            }
            Ok(())
        })
        .await?;
    let thread = ThreadId::new("thread:1")?;
    let reads = SqlReads::new(store);
    let found = reads.thread_attachment_ids(&thread, false).await?;
    let file = talia_prims::ids::muse_answer_file("thread:1", &request("muse"), "long");
    assert_eq!(found, Vec::from_iter(file));
    Ok(())
}
