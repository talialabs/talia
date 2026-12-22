//! `thread_attachment_ids` against upstream's `getThreadAttachmentIds` on the
//! same rows, as `talia-log/tests/upstream/purge.mjs` recorded them.

use anyhow::Result;
use serde_json::Value;
use talia_kernel::Reads;
use talia_model::ThreadId;
use talia_reads::SqlReads;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};

const RECORDED: &str = include_str!("../../../talia-log/tests/upstream/expected/purge.json");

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
