//! Temporary: how long the indexes of `ahead.rs` take on a large history.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use talia_store::rusqlite::{Connection, params};
use talia_store::{Error, StateDir, Store};
use tempfile::TempDir;

use crate::{ahead::INDEXES, open};

const EVENTS: i64 = 3_800_000;
const MESSAGES: i64 = 150_000;

fn forget(directory: &TempDir) {
    let file = std::fs::File::open(StateDir::new(directory.path()).database()).unwrap();
    file.sync_all().unwrap();
    rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed).unwrap();
}

/// `chars` is the longest payload of an event; they are evenly spread below it.
async fn build(directory: &TempDir, chars: usize) -> u64 {
    open(directory).await.close().await;
    let database = StateDir::new(directory.path()).database();
    let mut conn = Connection::open(&database).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF; PRAGMA cache_size = -200000",
    )
    .unwrap();
    let sql = "SELECT 'DROP ' || type || ' ' || name FROM sqlite_schema WHERE sql IS NOT NULL
        AND type IN ('index', 'trigger')
        AND tbl_name IN ('orchestration_events', 'orchestration_v2_projection_messages')";
    let drops: Vec<String> = conn
        .prepare(sql)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    conn.execute_batch(&drops.join(";")).unwrap();
    let text = "x".repeat(chars.max(900));
    let tx = conn.transaction().unwrap();
    {
        let mut event = tx
            .prepare(
                "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
                   stream_version, event_type, occurred_at, command_id, actor_kind, payload_json,
                   metadata_json, application_event_version)
                 VALUES (?1, 'thread', ?2, ?3, 'turn-item.updated', '2026-12-01T00:00:00.000Z', ?4,
                   'provider', ?5, '{}', 2)",
            )
            .unwrap();
        for i in 0..EVENTS {
            let payload = &text[..(i as usize * 7919) % chars];
            event
                .execute(params![
                    format!("event:{i:022}"),
                    format!("thread:{:022}", i % 3000),
                    i / 3000,
                    (i % 50 == 0).then(|| format!("command:{i:022}")),
                    format!("{{\"output\":\"{payload}\"}}"),
                ])
                .unwrap();
        }
        let mut message = tx
            .prepare(
                "INSERT INTO orchestration_v2_projection_messages (message_id, thread_id, role,
                   streaming, created_at, updated_at, payload_json)
                 VALUES (?1, ?2, ?3, 0, 'x', 'x', ?4)",
            )
            .unwrap();
        for i in 0..MESSAGES {
            message
                .execute(params![
                    format!("message:{i:022}"),
                    format!("thread:{:022}", i % 3000),
                    if i % 5 == 0 { "user" } else { "assistant" },
                    format!("{{\"createdBy\":\"user\",\"text\":\"{}\"}}", &text[..900]),
                ])
                .unwrap();
        }
    }
    tx.commit().unwrap();
    conn.execute_batch(
        "CREATE INDEX idx_orch_events_command_id ON orchestration_events(command_id);
         CREATE TABLE probe (at INTEGER);",
    )
    .unwrap();
    conn.close().unwrap();
    std::fs::metadata(&database).unwrap().len()
}

async fn measure(chars: usize) {
    let mut said = Vec::new();
    let directory = TempDir::new().unwrap();
    let begun = Instant::now();
    let size = build(&directory, chars).await;
    said.push(format!(
        "{} MB, made in {:?}",
        size / 1_000_000,
        begun.elapsed()
    ));

    // As it was: both in the start, nothing read before. Taken back each time.
    for cold in [true, false, true, false] {
        for (name, sql) in INDEXES {
            if cold {
                forget(&directory);
            }
            let store = open(&directory).await;
            let took = store
                .exclusive(move |conn| {
                    let begun = Instant::now();
                    conn.execute_batch(&format!("BEGIN IMMEDIATE; {sql}"))?;
                    let took = begun.elapsed();
                    conn.execute_batch("ROLLBACK")?;
                    Ok::<_, Error>(took)
                })
                .await
                .unwrap();
            said.push(format!("cold {cold}, {name}: {took:?}"));
            store.close().await;
        }
    }

    for _ in 0..3 {
        forget(&directory);
        let begun = Instant::now();
        let store = open(&directory).await;
        said.push(format!("the start now: {:?}", begun.elapsed()));
        let ended = Arc::new(AtomicBool::new(false));
        let writes = tokio::spawn({
            let (store, ended): (Store, _) = (store.clone(), Arc::clone(&ended));
            async move {
                let mut waits = Vec::new();
                while !ended.load(Ordering::Relaxed) {
                    let begun = Instant::now();
                    let write = store.write(|tx| {
                        tx.execute("INSERT INTO probe VALUES (1)", [])?;
                        Ok::<_, Error>(())
                    });
                    write.await.unwrap();
                    waits.push(begun.elapsed());
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                waits.sort();
                waits
            }
        });
        let begun = Instant::now();
        assert!(store.make_missing_indexes().await.unwrap());
        let took = begun.elapsed();
        ended.store(true, Ordering::Relaxed);
        let waits = writes.await.unwrap();
        let longest: Vec<_> = waits.iter().rev().take(4).collect();
        said.push(format!(
            "after the start: {took:?}; {} writes meanwhile, the longest {longest:?}",
            waits.len()
        ));
        store
            .exclusive(|conn| {
                Ok::<_, Error>(conn.execute_batch(
                    "DROP INDEX orchestration_v2_projection_messages_resuming_idx;
                     DROP INDEX idx_orch_events_command_id;
                     CREATE INDEX idx_orch_events_command_id ON orchestration_events(command_id);",
                )?)
            })
            .await
            .unwrap();
        store.close().await;
    }
    // nextest shows only what fails.
    panic!("MEASURED\n{}", said.join("\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn small_payloads() {
    measure(200).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn larger_payloads() {
    measure(1_600).await;
}
