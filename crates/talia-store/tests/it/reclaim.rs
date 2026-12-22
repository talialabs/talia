//! The rewrite of a database that cannot shrink on its own.

use talia_store::rusqlite::Connection;
use talia_store::{Error, RewriteError, StateDir, Store};
use tempfile::TempDir;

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
        assert!(
            written_by_triggers.iter().any(|word| word.starts_with(id)),
            "{id}"
        );
    }
    // Emptied, so that only the rewrite can have filled them again.
    script(
        &store,
        "INSERT INTO orchestration_v2_message_search (orchestration_v2_message_search) \
         VALUES ('delete-all'); \
         INSERT INTO orchestration_v2_message_cjk_search (orchestration_v2_message_cjk_search) \
         VALUES ('delete-all')",
    )
    .await;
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
    let kept_in_memory = store
        .exclusive(|conn| -> Result<i64, Error> {
            Ok(conn.query_row("PRAGMA temp_store", [], |row| row.get(0))?)
        })
        .await;
    assert_eq!(kept_in_memory.unwrap(), 2);
    let again = store.rewrite().await;
    assert!(
        matches!(again, Err(RewriteError::ShrinksByItself)),
        "{again:?}"
    );
}

#[tokio::test]
async fn a_rewrite_that_fails_leaves_a_database_that_goes_on() {
    let directory = TempDir::new().unwrap();
    let store = old(&directory).await;
    fill(&store).await;
    // The second index is missing, so filling them again fails after the first.
    script(&store, "DROP TABLE orchestration_v2_message_cjk_search").await;
    let searched = "SELECT count(*) FROM orchestration_v2_message_search \
                    WHERE orchestration_v2_message_search MATCH 'walrus'";
    let found = number(&store, searched).await;
    assert!(found > 0);

    let failed = store.rewrite().await;
    assert!(matches!(failed, Err(RewriteError::Store(_))), "{failed:?}");

    assert_eq!(number(&store, searched).await, found);
    script(&store, "CREATE TABLE after (n INTEGER)").await;
}
