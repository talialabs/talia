//! Which databases are opened, refused or imported.

use std::fs;

use talia_store::{Error, HEAD, StateDir};
use tempfile::TempDir;

use crate::{number, open, open_at, script};

async fn message_after(directory: &TempDir) -> String {
    match open_at(directory, HEAD).await {
        Ok(_) => panic!("opened"),
        Err(error) => error.to_string(),
    }
}

#[tokio::test]
async fn refuses_a_newer_database_without_writing() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    script(
        &store,
        format!(
            "INSERT INTO effect_sql_migrations (migration_id, name) VALUES ({}, 'Later')",
            HEAD + 1
        ),
    )
    .await;
    store.close().await;
    let database = StateDir::new(directory.path()).database();
    let before = fs::read(&database).unwrap();

    let message = message_after(&directory).await;
    assert!(
        message.contains(&format!(
            "does not support database migration {}_Later",
            HEAD + 1
        )),
        "{message}"
    );
    assert_eq!(fs::read(&database).unwrap(), before);
}

#[tokio::test]
async fn refuses_a_history_that_would_skip_a_migration() {
    let directory = TempDir::new().unwrap();
    let store = open_at(&directory, 80).await.unwrap();
    script(
        &store,
        "UPDATE effect_sql_migrations SET name = 'Other' WHERE migration_id = 70",
    )
    .await;
    store.close().await;
    let message = message_after(&directory).await;
    assert!(message.contains("would skip 70_"), "{message}");
}

#[tokio::test]
async fn renumbers_a_preview_history() {
    let directory = TempDir::new().unwrap();
    let store = open_at(&directory, 55).await.unwrap();
    // As a preview of V2 recorded it: V2 as 54, without the 54 that main added.
    script(
        &store,
        "DELETE FROM effect_sql_migrations WHERE migration_id >= 54;
         INSERT INTO effect_sql_migrations (migration_id, name) VALUES (54, 'OrchestrationV2');
         ALTER TABLE projection_threads DROP COLUMN auto_settle_disabled_at;",
    )
    .await;
    store.close().await;

    let store = open(&directory).await;
    assert_eq!(store.applied_migrations()[0].0, 54);
    assert_eq!(
        number(&store, "SELECT COUNT(*) FROM effect_sql_migrations").await,
        i64::from(HEAD)
    );
    assert_eq!(
        number(
            &store,
            "SELECT COUNT(*) FROM pragma_table_info('projection_threads') \
             WHERE name = 'auto_settle_disabled_at'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn refuses_data_that_only_an_older_migration_could_upgrade() {
    for (at, sql, migration) in [
        (
            49,
            "INSERT INTO projection_threads (thread_id, project_id, title, created_at, \
             updated_at, linked_pull_request_json) VALUES ('t', 'p', 'T', 'x', 'x', '{}')"
                .to_owned(),
            "50_",
        ),
        (
            63,
            r#"INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title,
               default_provider, runtime_mode, interaction_mode, created_at, updated_at,
               payload_json) VALUES ('t', 'p', 'T', 'codex', 'full-access', 'default', 'x', 'x',
               '{"linkedPullRequest":{}}')"#
                .to_owned(),
            "64_",
        ),
        (
            54,
            (0..10)
                .map(|index| {
                    format!(
                        "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, \
                         stream_version, event_type, occurred_at, actor_kind, payload_json, \
                         metadata_json) VALUES ('e{index}', 'thread', 't{index}', 0, \
                         'thread.settled', '2026-09-04T13:00:0{index}.000Z', 'client', \
                         '{{\"settledAt\":\"2026-09-04T13:00:0{index}.000Z\"}}', \
                         '{{\"origin\":{{\"appVersion\":\"0.0.37\"}}}}');"
                    )
                })
                .collect(),
            "66_",
        ),
    ] {
        let directory = TempDir::new().unwrap();
        let store = open_at(&directory, at).await.unwrap();
        script(&store, sql).await;
        store.close().await;
        let message = message_after(&directory).await;
        assert!(message.contains(migration), "{message}");
        // Nothing moved.
        let store = open_at(&directory, at).await.unwrap();
        assert_eq!(
            number(
                &store,
                "SELECT MAX(migration_id) FROM effect_sql_migrations"
            )
            .await,
            i64::from(at)
        );
    }
}

/// The backfills read the messages 500 at a time.
#[tokio::test]
async fn backfills_every_page() {
    let directory = TempDir::new().unwrap();
    let store = open_at(&directory, 80).await.unwrap();
    let quote = "[Assistant quote](t3-citation://v1/e/t/m?text=%E7%81%AF%E5%8F%B0&start=0&end=2&prefix=&suffix=)";
    script(
        &store,
        format!(
            "WITH RECURSIVE n(i) AS (SELECT -1 UNION ALL SELECT i + 1 FROM n WHERE i < 1100) \
             INSERT INTO orchestration_v2_projection_messages (rowid, message_id, thread_id, \
             role, streaming, created_at, updated_at, payload_json) \
             SELECT i, printf('message-%05d', i), 't', 'user', 0, 'x', 'x', \
             json_object('text', '{quote} [a\\.b](c)') FROM n"
        ),
    )
    .await;
    store.close().await;

    let store = open(&directory).await;
    for column in ["search_text = '灯台 a.b'", "cjk_bigrams = '灯台'"] {
        let count = store
            .read(move |conn| -> Result<i64, Error> {
                Ok(conn.query_row(
                    &format!(
                        "SELECT COUNT(*) FROM orchestration_v2_projection_messages WHERE {column}"
                    ),
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(count, 1102, "{column}");
    }
}

#[tokio::test]
async fn imports_a_v1_database_and_leaves_it_alone() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    {
        let store = open_at(&directory, 54).await.unwrap();
        script(
            &store,
            "INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json, \
             created_at, updated_at) VALUES ('p', 'P', '/p', '[]', 'x', 'x')",
        )
        .await;
        store.close().await;
    }
    fs::rename(state.database(), state.legacy_database()).unwrap();
    let legacy = fs::read(state.legacy_database()).unwrap();
    // What a crashed import leaves, with a process id that cannot be alive.
    let abandoned = directory.path().join(".v2-import-2147483647-abc123");
    let in_use = directory
        .path()
        .join(format!(".v2-import-{}-abc123", std::process::id()));
    fs::create_dir(&abandoned).unwrap();
    fs::create_dir(&in_use).unwrap();

    let store = open(&directory).await;
    assert_eq!(number(&store, "PRAGMA auto_vacuum").await, 2);
    assert_eq!(
        number(
            &store,
            "SELECT COUNT(*) FROM orchestration_events WHERE event_type = 'project.created'"
        )
        .await,
        1
    );
    assert_eq!(fs::read(state.legacy_database()).unwrap(), legacy);
    assert!(!abandoned.exists());
    assert!(in_use.exists());
}

#[tokio::test]
async fn does_not_replace_a_database_that_went_missing() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    let wal = directory.path().join("statev2.sqlite-wal");
    fs::write(&wal, "commits").unwrap();
    let message = message_after(&directory).await;
    assert!(message.contains("write-ahead log"), "{message}");
    assert!(!state.database().exists());

    fs::remove_file(&wal).unwrap();
    std::os::unix::fs::symlink(directory.path().join("gone"), state.database()).unwrap();
    let message = message_after(&directory).await;
    assert!(message.contains("points to a missing file"), "{message}");
}

#[tokio::test]
async fn says_what_to_do_about_a_damaged_database() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    fs::write(state.database(), [b'x'; 8192]).unwrap();
    let error = open_at(&directory, HEAD).await.err().unwrap();
    assert!(matches!(error, Error::Damaged { .. }), "{error}");
}
