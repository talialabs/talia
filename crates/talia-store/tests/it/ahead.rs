//! The indexes of upstream's migrations past the pin, and talia's own
//! (`migrations/ahead.rs`).

use std::sync::mpsc;

use talia_store::rusqlite::Connection;
use talia_store::{HEAD, Store, empty_at_head};
use tempfile::TempDir;

use crate::{number, open, options, script};

/// The first two with what upstream's migration of 18a057ef4 and 46297a77e runs.
pub(crate) const INDEXES: [(&str, &str); 3] = [
    (
        "idx_orch_events_command_id",
        "DROP INDEX IF EXISTS idx_orch_events_stream_sequence;
         DROP INDEX IF EXISTS idx_orch_events_command_id;
         CREATE INDEX idx_orch_events_command_id
    ON orchestration_events(command_id)
    WHERE command_id IS NOT NULL
  ;",
    ),
    (
        "orchestration_v2_projection_messages_resuming_idx",
        "CREATE INDEX IF NOT EXISTS orchestration_v2_projection_messages_resuming_idx
    ON orchestration_v2_projection_messages(thread_id, updated_at DESC, message_id DESC)
    WHERE role = 'user' AND CASE WHEN json_valid(payload_json) THEN
    json_extract(payload_json, '$.createdBy') = 'user'
    OR (json_extract(payload_json, '$.createdBy') = 'agent'
      AND json_extract(payload_json, '$.creationSource') = 'mcp')
  END
  ;",
    ),
    ("talia_messages_counted_idx", ""),
];

/// What the first of them also drops.
pub(crate) const DROPPED: &str = "idx_orch_events_stream_sequence";

/// A database at `HEAD` as a talia without them left it, with rows.
const AS_BEFORE: &str = "
    CREATE INDEX idx_orch_events_stream_sequence
      ON orchestration_events(aggregate_kind, stream_id, sequence);
    DROP INDEX orchestration_v2_projection_messages_resuming_idx;
    DROP INDEX talia_messages_counted_idx;
    DROP INDEX idx_orch_events_command_id;
    CREATE INDEX idx_orch_events_command_id ON orchestration_events(command_id);
    INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version,
      event_type, occurred_at, command_id, actor_kind, payload_json, metadata_json,
      application_event_version)
    VALUES ('e1', 'thread', 't', 0, 'thread.created', 'x', 'c1', 'server', '{}', '{}', 2),
      ('e2', 'thread', 't', 1, 'node.updated', 'x', NULL, 'provider', '{}', '{}', 2);
    INSERT INTO orchestration_v2_projection_messages (message_id, thread_id, role, streaming,
      created_at, updated_at, payload_json)
    VALUES ('m1', 't', 'user', 0, 'x', 'x', '{\"createdBy\":\"user\"}'),
      ('m2', 't', 'user', 0, 'x', 'x', 'not json');";

fn made(conn: &Connection) -> Vec<Option<String>> {
    let sql = "SELECT (SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = ?1)";
    { INDEXES.iter() }
        .map(|(name, _)| conn.query_row(sql, [name], |row| row.get(0)).unwrap())
        .collect()
}

async fn made_in(store: &Store) -> Vec<Option<String>> {
    store
        .read(|conn| Ok::<_, talia_store::Error>(made(conn)))
        .await
        .unwrap()
}

async fn has_dropped(store: &Store) -> bool {
    let sql = "SELECT COUNT(*) FROM sqlite_schema WHERE name = 'idx_orch_events_stream_sequence'";
    number(store, sql).await == 1
}

/// Opens as a server does; which migrations it told of and what it said of a copy.
async fn open_as_a_server(directory: &TempDir) -> (Store, Vec<u32>, Vec<String>) {
    let (step, steps) = mpsc::channel();
    let (tell, told) = mpsc::channel();
    let mut options = options(directory);
    options.progress = Box::new(move |progress| step.send(progress.id).unwrap());
    options.backup = Some(Box::new(move |what| tell.send(what.to_owned()).unwrap()));
    let store = Store::open(options).await.unwrap();
    (store, steps.try_iter().collect(), told.try_iter().collect())
}

const WITH_A_COMMAND: &str = "SELECT COUNT(*) FROM orchestration_events
    INDEXED BY idx_orch_events_command_id WHERE command_id = 'c1'";

#[tokio::test]
async fn a_database_at_head_gets_them_after_the_start_without_a_copy_or_a_migration() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    script(&store, AS_BEFORE).await;
    // More rows than are read at once, and numbers that are not there.
    let more = "INSERT INTO orchestration_events (sequence, event_id, aggregate_kind, stream_id,
          stream_version, event_type, occurred_at, command_id, actor_kind, payload_json,
          metadata_json, application_event_version)
        VALUES (25000, 'e3', 'thread', 't', 2, 'x', 'x', 'c1', 'server', '{}', '{}', 2);";
    script(&store, more).await;
    store.close().await;

    let (store, steps, told) = open_as_a_server(&directory).await;
    assert_eq!((steps, told), (vec![], vec![]));
    let before = made_in(&store).await;
    assert!(!before[0].as_ref().unwrap().contains("IS NOT NULL"));
    assert_eq!(before[1..], [None, None]);
    assert_eq!(number(&store, WITH_A_COMMAND).await, 2);

    assert!(store.make_missing_indexes().await.unwrap());
    assert_eq!(store.applied_migrations(), []);
    // A talia from before, put back, continues this history.
    let latest = "SELECT MAX(migration_id) FROM effect_sql_migrations";
    assert_eq!(number(&store, latest).await, i64::from(HEAD));
    assert_eq!(made_in(&store).await, made(&empty_at_head().unwrap()));
    assert_eq!(number(&store, WITH_A_COMMAND).await, 2);
    store.close().await;
}

/// A talia that names the old index can be gone back to until the start after
/// the one that made the new ones.
#[tokio::test]
async fn the_old_one_goes_at_the_next_start() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    assert!(!has_dropped(&store).await, "in a new database");
    script(&store, AS_BEFORE).await;
    // More rows than are read at once, of more than one stream.
    let more = "WITH RECURSIVE n(i) AS (SELECT 3 UNION ALL SELECT i + 1 FROM n WHERE i < 25000)
        INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version,
          event_type, occurred_at, actor_kind, payload_json, metadata_json,
          application_event_version)
        SELECT 'e' || i, iif(i % 9, 'thread', 'project'), 's' || i % 7, i, 'x', 'x', 'server',
          '{}', '{}', 2 FROM n;";
    script(&store, more).await;
    assert!(store.make_missing_indexes().await.unwrap());
    assert_eq!(made_in(&store).await, made(&empty_at_head().unwrap()));
    assert!(
        has_dropped(&store).await,
        "in the start that made the others"
    );
    store.close().await;

    let (store, steps, told) = open_as_a_server(&directory).await;
    assert_eq!((steps, told), (vec![], vec![]));
    assert!(has_dropped(&store).await, "before the server answers");
    let run = "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider,
        status, requested_at, payload_json) VALUES ('r', 't', 1, 'codex', 'running', 'now', '{}');";
    script(&store, run).await;
    assert!(!store.make_missing_indexes().await.unwrap());
    assert!(has_dropped(&store).await, "while an agent works");
    script(&store, "DELETE FROM orchestration_v2_projection_runs").await;
    assert!(store.make_missing_indexes().await.unwrap());
    assert!(!has_dropped(&store).await);
    let events = "SELECT COUNT(*) FROM orchestration_events";
    assert_eq!(number(&store, events).await, 25_000);
    let latest = "SELECT MAX(migration_id) FROM effect_sql_migrations";
    assert_eq!(number(&store, latest).await, i64::from(HEAD));
    // Nothing is left to do.
    assert!(store.make_missing_indexes().await.unwrap());
    store.close().await;
}

#[tokio::test]
async fn they_wait_for_the_agents() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    let run = "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider,
        status, requested_at, payload_json) VALUES ('r', 't', 1, 'codex', 'running', 'now', '{}');";
    script(&store, run).await;
    // Nothing is left to do in a new database.
    assert!(store.make_missing_indexes().await.unwrap());
    script(&store, AS_BEFORE).await;
    let before = made_in(&store).await;
    assert!(!store.make_missing_indexes().await.unwrap());
    assert_eq!(made_in(&store).await, before);
    script(
        &store,
        "UPDATE orchestration_v2_projection_runs SET status = 'completed'",
    )
    .await;
    assert!(store.make_missing_indexes().await.unwrap());
    assert_eq!(made_in(&store).await, made(&empty_at_head().unwrap()));
    store.close().await;
}

/// Each saves time only, so the others are made and nobody asks again.
#[tokio::test]
async fn one_that_cannot_be_made_is_left_out() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    let taken = "CREATE TABLE orchestration_v2_projection_messages_resuming_idx (a);";
    script(&store, format!("{AS_BEFORE}{taken}")).await;
    assert!(store.make_missing_indexes().await.unwrap());
    let made = made_in(&store).await;
    assert!(made[0].as_ref().unwrap().contains("IS NOT NULL"));
    assert_eq!(made[1], None);
    assert!(made[2].is_some(), "the one after it");
    // The old one stays as long as one is missing.
    assert!(store.make_missing_indexes().await.unwrap());
    assert!(has_dropped(&store).await);
    let events = "SELECT COUNT(*) FROM orchestration_events";
    assert_eq!(number(&store, events).await, 2);
    store.close().await;
}

/// At a later pin upstream's own migrations run over them.
#[test]
fn upstreams_migrations_can_run_afterwards() {
    let conn = empty_at_head().unwrap();
    let before = made(&conn);
    assert!(before.iter().all(Option::is_some));
    for (_, sql) in INDEXES {
        conn.execute_batch(sql).unwrap();
    }
    assert_eq!(made(&conn), before);
}
