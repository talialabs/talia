//! The rewrite of a database that cannot shrink on its own.

use std::process::Command;

use rustix::process::{Resource, Signal, getrlimit, setrlimit};
use talia_store::rusqlite::Connection;
use talia_store::{Error, RewriteError, StateDir, Store, shrink_copy, write_into};
use tempfile::TempDir;
use tokio::signal::unix::{SignalKind, signal};

use crate::{number, open, script};

/// A database from before automatic shrinking, as an import can bring.
async fn old(directory: &TempDir) -> Store {
    open(directory).await.close().await;
    let database = Connection::open(StateDir::new(directory.path()).database()).unwrap();
    for pragma in [
        "PRAGMA journal_mode = DELETE",
        "PRAGMA auto_vacuum = NONE",
        "VACUUM",
        "PRAGMA journal_mode = WAL",
    ] {
        let mut statement = database.prepare(pragma).unwrap();
        let mut rows = statement.query([]).unwrap();
        while rows.next().unwrap().is_some() {}
    }
    drop(database);
    open(directory).await
}

fn thread(id: &str, archived: &str, payload: &str) -> String {
    format!(
        "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title, \
         default_provider, runtime_mode, interaction_mode, created_at, updated_at, archived_at, \
         payload_json) VALUES ('{id}', 'p', 't', 'codex', 'full-access', 'default', 'now', 'now', \
         {archived}, '{payload}');"
    )
}

fn message(id: &str, thread: &str, role: &str, streaming: u8, text: &str, cjk: &str) -> String {
    format!(
        "INSERT INTO orchestration_v2_projection_messages (message_id, thread_id, role, \
         streaming, created_at, updated_at, payload_json, cjk_bigrams) VALUES ('{id}', '{thread}', \
         '{role}', {streaming}, 'now', 'now', json_object('text', '{text}'), {cjk});"
    )
}

/// Messages of every kind the indexes treat differently, with gaps in their
/// row numbers and free pages between them.
async fn fill(store: &Store) {
    let placeholder = "[User attached one or more files without additional text. Respond using \
                       the conversation context and the attached files.]";
    let ultrathink = format!("Ultrathink:\u{a0}\n{placeholder}");
    let mut sql = String::new();
    sql += &thread("live", "NULL", "{}");
    sql += &thread("archived", "'now'", "{}");
    sql += &thread("side", "NULL", r#"{"lineage":{"sideChat":true}}"#);
    sql += "CREATE TABLE scratch (bytes BLOB);";
    sql += "INSERT INTO scratch VALUES (randomblob(3000000));";
    sql += &message("gone", "live", "assistant", 0, "deleted later", "NULL");
    for (id, thread, role, streaming, text, cjk) in [
        ("m1", "live", "user", 0, "where is the walrus", "NULL"),
        ("m2", "live", "assistant", 0, "it’s ‘here’", "NULL"),
        ("m3", "live", "assistant", 1, "still writing", "NULL"),
        ("m4", "live", "system", 0, "a notice", "NULL"),
        ("m5", "live", "user", 0, placeholder, "NULL"),
        ("m6", "live", "user", 0, &ultrathink, "NULL"),
        (
            "m7",
            "live",
            "user",
            0,
            "Ultrathink: about walruses",
            "NULL",
        ),
        (
            "m8",
            "live",
            "user",
            0,
            "東京の天気",
            "'東京 京の の天 天気'",
        ),
        ("m9", "archived", "user", 0, "archived walrus", "'東京'"),
        ("m10", "side", "user", 0, "side walrus", "NULL"),
    ] {
        sql += &message(id, thread, role, streaming, text, cjk);
    }
    sql += "DELETE FROM orchestration_v2_projection_messages WHERE message_id = 'gone';";
    sql += "UPDATE orchestration_v2_projection_messages SET search_text = 'where is the narwhal' \
            WHERE message_id = 'm1';";
    sql += "UPDATE orchestration_v2_projection_messages SET streaming = 1 WHERE message_id = 'm1';";
    sql += "UPDATE orchestration_v2_projection_messages SET streaming = 0 WHERE message_id = 'm1';";
    sql += "DELETE FROM scratch;";
    script(store, sql).await;
}

/// Where the writer keeps temporary tables: 2 is memory.
async fn temp_store(store: &Store) -> i64 {
    store
        .exclusive(|conn| -> Result<i64, Error> {
            Ok(conn.query_row("PRAGMA temp_store", [], |row| row.get(0))?)
        })
        .await
        .unwrap()
}

/// Every word of both search indexes, with the message it leads to.
async fn index(store: &Store) -> Vec<String> {
    store
        .exclusive(|conn| -> Result<Vec<String>, Error> {
            let mut words = Vec::new();
            for table in [
                "orchestration_v2_message_search",
                "orchestration_v2_message_cjk_search",
            ] {
                conn.execute_batch(&format!(
                    "CREATE VIRTUAL TABLE temp.words USING fts5vocab('main', '{table}', 'instance')"
                ))?;
                let mut statement = conn.prepare(
                    "SELECT coalesce(messages.message_id, '?') || ' ' || words.offset || ' ' || \
                     words.term FROM temp.words AS words \
                     LEFT JOIN orchestration_v2_projection_messages AS messages \
                     ON messages.rowid = words.doc ORDER BY 1",
                )?;
                let rows = statement.query_map([], |row| row.get(0))?;
                words.extend(rows.collect::<Result<Vec<String>, _>>()?);
                drop(statement);
                conn.execute_batch("DROP TABLE temp.words")?;
            }
            Ok(words)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_rewrite_makes_the_database_shrink_and_leaves_search_as_it_was() {
    let directory = TempDir::new().unwrap();
    let store = old(&directory).await;
    fill(&store).await;
    let written_by_triggers = index(&store).await;
    for id in ["m1", "m2", "m7", "m8"] {
        let indexed = |word: &String| word.starts_with(id);
        assert!(written_by_triggers.iter().any(indexed), "{id}");
    }
    let before = store.size().await.unwrap();
    assert!(before.needs_rewrite());
    assert!(before.free_bytes > 2_000_000, "{before:?}");

    store.check_rewrite().await.unwrap();
    store.rewrite().await.unwrap();

    let after = store.size().await.unwrap();
    assert_eq!(after.auto_vacuum, 2);
    assert!(
        after.database_bytes < before.database_bytes - 2_000_000,
        "{after:?}"
    );
    assert_eq!(index(&store).await, written_by_triggers);
    let messages = "SELECT count(*) FROM orchestration_v2_projection_messages";
    assert_eq!(number(&store, messages).await, 10);
    let sound = "SELECT integrity_check = 'ok' FROM pragma_integrity_check";
    assert_eq!(number(&store, sound).await, 1);
    assert_eq!(temp_store(&store).await, 2);
    let again = store.rewrite().await;
    assert!(
        matches!(again, Err(RewriteError::ShrinksByItself)),
        "{again:?}"
    );
}

/// `VACUUM` keeps the row numbers today. If it did not, the indexes, emptied
/// here, must be filled exactly as the triggers had them.
#[tokio::test]
async fn a_rewrite_that_renumbers_messages_fills_the_search_indexes_again() {
    let directory = TempDir::new().unwrap();
    let store = old(&directory).await;
    fill(&store).await;
    let written_by_triggers = index(&store).await;
    script(
        &store,
        "INSERT INTO orchestration_v2_message_search (orchestration_v2_message_search) \
         VALUES ('delete-all'); \
         INSERT INTO orchestration_v2_message_cjk_search (orchestration_v2_message_cjk_search) \
         VALUES ('delete-all')",
    )
    .await;

    let renumbering =
        "VACUUM; UPDATE orchestration_v2_projection_messages SET rowid = rowid + 1000";
    store.rewrite_with(renumbering).await.unwrap();

    assert_eq!(index(&store).await, written_by_triggers);
}

#[tokio::test]
async fn a_rewrite_that_fails_leaves_a_database_that_goes_on() {
    let directory = TempDir::new().unwrap();
    let store = old(&directory).await;
    fill(&store).await;
    let before = index(&store).await;

    let failed = store.rewrite_with("VACUUM nowhere").await;
    assert!(matches!(failed, Err(RewriteError::Store(_))), "{failed:?}");

    assert!(store.size().await.unwrap().needs_rewrite());
    assert_eq!(index(&store).await, before);
    assert_eq!(temp_store(&store).await, 2);
    script(&store, "CREATE TABLE after (n INTEGER)").await;
}

/// By a connection that may only read, as an import does it.
#[tokio::test]
async fn what_is_written_anew_shrinks_from_then_on_and_finds_the_same() {
    let directory = TempDir::new().unwrap();
    let store = old(&directory).await;
    fill(&store).await;
    let written_by_triggers = index(&store).await;
    store.close().await;
    let before = std::fs::read(StateDir::new(directory.path()).database()).unwrap();

    let anew = TempDir::new().unwrap();
    let database = StateDir::new(directory.path()).database();
    let flags = talia_store::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let reader = Connection::open_with_flags(&database, flags).unwrap();
    assert!(write_into(&reader, &StateDir::new(anew.path()).database()).unwrap());
    drop(reader);

    assert!(std::fs::read(database).unwrap() == before, "it was written");
    let store = open(&anew).await;
    let size = store.size().await.unwrap();
    assert!(!size.needs_rewrite() && size.free_bytes == 0, "{size:?}");
    assert_eq!(index(&store).await, written_by_triggers);
}

#[tokio::test]
async fn free_pages_are_given_back_all_at_once() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    fill(&store).await;
    let before = index(&store).await;
    let more = "CREATE TABLE scrap (bytes BLOB); INSERT INTO scrap VALUES (randomblob(3000000));";
    script(&store, more).await;
    store.close().await;

    let database = StateDir::new(directory.path()).database();
    let empty = |conn: &Connection| Ok(conn.execute_batch("DELETE FROM scrap")?);
    shrink_copy(&database, empty).unwrap();

    let store = open(&directory).await;
    let size = store.size().await.unwrap();
    assert!(!size.needs_rewrite() && size.free_bytes == 0, "{size:?}");
    let file = std::fs::metadata(&database).unwrap();
    assert!(file.len() < 2_000_000, "{} bytes", file.len());
    assert_eq!(index(&store).await, before);
    let sound = "SELECT integrity_check = 'ok' FROM pragma_integrity_check";
    assert_eq!(number(&store, sound).await, 1);
}

/// Many large writes in a row, each of which would make the log longer.
#[tokio::test]
async fn the_log_stays_short_while_much_is_written() {
    const MB: u64 = 1024 * 1024;
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    script(&store, "CREATE TABLE bulk (bytes BLOB)").await;
    let log = StateDir::new(directory.path()).database();
    let log = log.with_file_name("statev2.sqlite-wal");
    for nth in 0..40 {
        script(&store, "INSERT INTO bulk VALUES (randomblob(1000000))").await;
        assert!(store.keep_log_short(MB).await.unwrap(), "{nth}");
        let length = std::fs::metadata(&log).unwrap().len();
        assert!(length < 4 * MB, "{nth}: {length}");
    }
}

/// A real write that the disk refuses, by a limit on the size of files. The
/// limit is a process's own, so the test runs itself in one.
#[tokio::test]
async fn a_disk_that_fills_leaves_the_database_and_no_log() {
    const ALONE: &str = "TALIA_TEST_SMALL_DISK";
    if std::env::var_os(ALONE).is_none() {
        let alone = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "reclaim::a_disk_that_fills_leaves_the_database_and_no_log",
            ])
            .env(ALONE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&alone.stdout);
        assert!(
            alone.status.success() && said.contains("1 passed"),
            "{alone:?}"
        );
        return;
    }
    // Writing past the limit sends a signal that would end the process.
    let _signal = signal(SignalKind::from_raw(Signal::XFSZ.as_raw())).unwrap();
    let directory = TempDir::new().unwrap();
    let store = old(&directory).await;
    script(
        &store,
        "CREATE TABLE bulk (bytes BLOB); INSERT INTO bulk VALUES (randomblob(8000000))",
    )
    .await;
    script(&store, "PRAGMA wal_checkpoint(TRUNCATE)").await;
    let database = StateDir::new(directory.path()).database();
    let size = std::fs::metadata(&database).unwrap().len();
    // Room for the temporary copy, not for the log, which adds a header to
    // each page.
    let mut limit = getrlimit(Resource::Fsize);
    limit.current = Some(size + size / 300);
    setrlimit(Resource::Fsize, limit).unwrap();

    let failed = store.rewrite().await;
    assert!(matches!(failed, Err(RewriteError::Store(_))), "{failed:?}");

    let log = database.with_file_name("statev2.sqlite-wal");
    assert_eq!(std::fs::metadata(log).unwrap().len(), 0);
    assert!(store.size().await.unwrap().needs_rewrite());
    let kept = "SELECT sum(length(bytes)) FROM bulk";
    assert_eq!(number(&store, kept).await, 8_000_000);
    let sound = "SELECT integrity_check = 'ok' FROM pragma_integrity_check";
    assert_eq!(number(&store, sound).await, 1);
    script(&store, "CREATE TABLE after (n INTEGER)").await;
}

#[tokio::test]
async fn a_rewrite_is_refused_while_an_agent_works() {
    let directory = TempDir::new().unwrap();
    let store = old(&directory).await;
    let run = |status: &str| {
        format!(
            "DELETE FROM orchestration_v2_projection_runs; \
             INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider, \
             status, requested_at, payload_json) VALUES ('r', 't', 1, 'codex', '{status}', 'now', \
             '{{}}')"
        )
    };
    let effect = |status: &str| {
        format!(
            "DELETE FROM orchestration_v2_effect_outbox; \
             INSERT INTO orchestration_v2_effect_outbox (effect_id, command_id, thread_id, \
             effect_type, payload_json, status, available_at, created_at, updated_at) VALUES \
             ('e', 'c', 't', 'x', '{{}}', '{status}', 'now', 'now', 'now')"
        )
    };
    let refused =
        |result: Result<(), RewriteError>| matches!(result, Err(RewriteError::AgentsWorking));
    for status in ["preparing", "starting", "running", "waiting"] {
        script(&store, run(status)).await;
        assert!(refused(store.check_rewrite().await), "{status}");
        assert!(refused(store.rewrite().await), "{status}");
    }
    script(&store, run("completed")).await;
    script(&store, effect("running")).await;
    assert!(refused(store.check_rewrite().await));
    assert!(refused(store.rewrite().await));
    assert!(store.size().await.unwrap().needs_rewrite());

    script(&store, effect("pending")).await;
    store.rewrite().await.unwrap();
}
