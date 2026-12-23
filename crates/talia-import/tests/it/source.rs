//! What can be imported, and that reading it leaves no trace.

use std::os::unix::fs::MetadataExt as _;
use std::sync::{Arc, Mutex};

use talia_import::Error;
use talia_store::HEAD;
use talia_store::rusqlite::Connection;

use crate::busy::load;
use crate::home::{Home, contents};

fn latest(conn: &Connection) -> u32 {
    let sql = "SELECT MAX(migration_id) FROM effect_sql_migrations";
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_database_is_upgraded_in_the_copy_only() {
    let home = Home::at(163).await;
    let before = contents(&home.from());
    let report = home.import().await.unwrap();
    assert_eq!(report.migrations, (163, HEAD));
    assert_eq!(latest(&home.imported()), HEAD);
    assert!(contents(&home.from()) == before, "the source changed");
}

/// Only `state.sqlite` is there, with rows that upstream's migrations rewrite in
/// JavaScript (`talia-store` compares those with upstream's).
#[tokio::test(flavor = "multi_thread")]
async fn a_home_of_the_first_generation_is_upgraded_in_the_copy_only() {
    let home = Home::at(49).await;
    home.database()
        .execute_batch(
            "INSERT INTO projection_projects
               (project_id, title, workspace_root, scripts_json, created_at, updated_at)
             VALUES ('p', 'app', '/nowhere/app', '[]', '2026-07-01', '2026-07-01');
             INSERT INTO projection_threads
               (thread_id, project_id, title, model_selection_json, created_at, updated_at,
                linked_pull_request_json)
             VALUES ('old', 'p', 'Old', '{\"instanceId\":\"codex\",\"model\":\"gpt-5.4\"}',
                     '2026-07-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z',
                     '{\"projectId\":\"p\",\"repository\":\"a/b\",\"number\":1,\
                       \"url\":\"https://github.com/a/b/pull/1\"}');",
        )
        .unwrap();
    let state = home.state();
    std::fs::rename(state.join("statev2.sqlite"), state.join("state.sqlite")).unwrap();
    let before = contents(&home.from());

    let report = home.import().await.unwrap();

    assert_eq!(report.migrations, (49, HEAD));
    assert_eq!((report.projects, report.threads), (1, 1));
    let db = home.imported();
    assert_eq!(latest(&db), HEAD);
    let link: String = db
        .query_row(
            "SELECT host || '/' || repository FROM projection_thread_pull_requests",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(link, "github.com/a/b");
    assert!(!home.to().join("userdata/state.sqlite").exists());
    assert!(contents(&home.from()) == before, "the source changed");
}

/// A disk that is not mounted, and a file that is gone while its log is not:
/// the older database beside it lacks everything since.
#[tokio::test(flavor = "multi_thread")]
async fn a_missing_newer_database_is_said_and_not_replaced_by_the_older() {
    let home = Home::at(HEAD).await;
    let state = home.state();
    let database = state.join("statev2.sqlite");
    std::fs::rename(&database, state.join("state.sqlite")).unwrap();
    std::fs::write(state.join("statev2.sqlite-wal"), "a log").unwrap();
    let gone = |error: Error| {
        let missing = matches!(
            &error,
            Error::Store(talia_store::Error::MissingDatabase { .. })
        );
        assert!(missing, "{error}");
    };
    gone(home.import().await.unwrap_err());
    std::fs::remove_file(state.join("statev2.sqlite-wal")).unwrap();
    std::os::unix::fs::symlink("/nowhere/statev2.sqlite", &database).unwrap();
    gone(home.import().await.unwrap_err());
    assert!(!home.to().exists());
    std::fs::remove_file(&database).unwrap();
    home.import().await.unwrap();
}

/// SQLite keeps the log beside the file, not beside the link to it.
#[tokio::test(flavor = "multi_thread")]
async fn a_linked_database_is_read_with_its_log() {
    for name in ["statev2.sqlite", "state.sqlite"] {
        let home = Home::at(HEAD).await;
        let elsewhere = tempfile::tempdir().unwrap();
        let file = elsewhere.path().join("moved.sqlite");
        std::fs::rename(home.state().join("statev2.sqlite"), &file).unwrap();
        std::os::unix::fs::symlink(&file, home.state().join(name)).unwrap();
        let writer = Connection::open(&file).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA wal_autocheckpoint = 0;
                 CREATE TABLE kept (value TEXT);
                 INSERT INTO kept VALUES ('only in the log');",
            )
            .unwrap();
        // Within one process the reader shares this writer's memory file, and
        // would set its read mark there: the writer's own is at the end now.
        let read = "SELECT COUNT(*) FROM kept";
        let count: i64 = writer.query_row(read, [], |row| row.get(0)).unwrap();
        assert_eq!(count, 1);
        let before = contents(elsewhere.path());
        home.import().await.unwrap();
        assert!(contents(elsewhere.path()) == before, "the source changed");
        let kept: String = home
            .imported()
            .query_row("SELECT value FROM kept", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, "only in the log");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn too_new_no_database_and_nothing_are_refused() {
    let home = Home::at(HEAD).await;
    let next = HEAD + 1;
    home.database()
        .execute(
            "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (?1, 'Later')",
            [next],
        )
        .unwrap();
    let before = contents(&home.path(""));
    let error = home.import().await.unwrap_err();
    assert!(
        matches!(error, Error::TooNew { found, .. } if found == next),
        "{error}"
    );
    assert!(
        contents(&home.path("")) == before,
        "a refusal left something"
    );

    let home = Home::bare();
    assert!(matches!(
        home.import().await.unwrap_err(),
        Error::NoSource(_)
    ));
    home.write(
        "from/userdata/state.sqlite",
        "This is not a database at all.",
    );
    let error = home.import().await.unwrap_err();
    assert!(matches!(error, Error::NotADatabase(..)), "{error}");
    home.write(
        "from/userdata/statev2.sqlite",
        "This is not a database at all.",
    );
    let error = home.import().await.unwrap_err();
    assert!(matches!(error, Error::NotADatabase(..)), "{error}");
    assert!(!home.to().exists());
}

/// A server has the database open, wrote what is still only in the log, and
/// goes on writing.
#[tokio::test(flavor = "multi_thread")]
async fn a_database_in_use_is_read_beside_its_writer() {
    let home = Home::at(HEAD).await;
    let writer = home.database();
    writer
        .execute_batch(
            "PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE kept (value TEXT);
             INSERT INTO kept VALUES ('committed');
             BEGIN IMMEDIATE;
             INSERT INTO kept VALUES ('not yet');",
        )
        .unwrap();
    let before = contents(&home.from());
    assert!(
        before
            .keys()
            .any(|path| path.ends_with("statev2.sqlite-wal"))
    );
    home.import().await.unwrap();
    assert!(contents(&home.from()) == before, "the source changed");
    let kept: String = home
        .imported()
        .query_row("SELECT group_concat(value) FROM kept", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, "committed");
    writer.execute_batch("COMMIT").unwrap();
}

/// A killed server leaves its log; reading must not clean it up.
#[tokio::test(flavor = "multi_thread")]
async fn a_crashed_server_s_log_is_read_and_stays() {
    let home = Home::at(HEAD).await;
    let state = home.state();
    let writer = home.database();
    writer
        .execute_batch("PRAGMA wal_autocheckpoint = 0; CREATE TABLE kept (value TEXT);")
        .unwrap();
    let left = tempfile::tempdir().unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("statev2.sqlite{suffix}");
        std::fs::copy(state.join(&name), left.path().join(&name)).unwrap();
    }
    drop(writer);
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("statev2.sqlite{suffix}");
        std::fs::copy(left.path().join(&name), state.join(&name)).unwrap();
    }
    let before = contents(&home.from());
    home.import().await.unwrap();
    assert!(contents(&home.from()) == before, "the source changed");
    let kept: i64 = home
        .imported()
        .query_row("SELECT COUNT(*) FROM kept", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 0);

    // Without its memory file the log cannot be read without making one.
    std::fs::remove_file(state.join("statev2.sqlite-shm")).unwrap();
    std::fs::remove_dir_all(home.to()).unwrap();
    let error = home.import().await.unwrap_err();
    assert!(matches!(error, Error::NeedsRecovery(_)), "{error}");
}

/// Upstream's first databases never give free space back, and a copy of pages
/// keeps what an upgrade dropped. The pairing codes are dropped by migration 31
/// from a home this old, and deleted by the import from a newer one.
#[tokio::test(flavor = "multi_thread")]
async fn no_free_space_and_no_pairing_code_is_left_in_the_copy() {
    const CODE: &str = "PAIRING-CODE-MADE-UP";
    for migration in [25, HEAD] {
        let home = Home::at(migration).await;
        let db = home.database();
        // As T3 Code's first files are, which `talia-store` does not make.
        if migration < HEAD {
            db.execute_batch("PRAGMA auto_vacuum = NONE; VACUUM;")
                .unwrap();
        }
        let role = if migration < HEAD { "role" } else { "scopes" };
        // More than the tables that later migrations make take over again.
        db.execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
             INSERT INTO auth_pairing_links
               (id, credential, method, {role}, subject, created_at, expires_at)
             SELECT 'link' || i, '{CODE}-' || i, 'one-time-token', 'owner', 'someone',
                    '2026-07-01', '2026-07-02'
             FROM n;"
        ))
        .unwrap();
        if migration < HEAD {
            // What migration 63 drops.
            db.execute_batch(
                "WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
                 INSERT INTO projection_thread_activities
                   (activity_id, thread_id, tone, kind, summary, payload_json, created_at)
                 SELECT 'a' || i, 't', 'info', 'tool', 's', hex(zeroblob(1000)), '2026-07-01'
                 FROM n;",
            )
            .unwrap();
        }
        drop(db);
        if migration < HEAD {
            let state = home.state();
            std::fs::rename(state.join("statev2.sqlite"), state.join("state.sqlite")).unwrap();
        }
        let holds_code = |root: &std::path::Path| {
            contents(root).values().flatten().any(|bytes| {
                bytes
                    .windows(CODE.len())
                    .any(|found| found == CODE.as_bytes())
            })
        };
        assert!(holds_code(&home.from()), "{migration}");
        let before = contents(&home.from());

        home.import().await.unwrap();

        assert!(!holds_code(&home.to()), "{migration}");
        let db = home.imported();
        let pragma = |name: &str| -> i64 {
            db.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(pragma("auto_vacuum"), 2);
        if migration < HEAD {
            let size = pragma("page_count") * pragma("page_size");
            assert!(size < 2 * 1024 * 1024, "{size} bytes");
        }
        assert!(contents(&home.from()) == before, "the source changed");
    }
}

/// The message ids with the word, by the row numbers that the search keeps.
fn found(conn: &Connection) -> Vec<(i64, String)> {
    let sql = "SELECT messages.rowid, messages.message_id
         FROM orchestration_v2_message_search AS search
         JOIN orchestration_v2_projection_messages AS messages ON messages.rowid = search.rowid
         WHERE search.text MATCH 'parity' ORDER BY 1";
    let mut statement = conn.prepare(sql).unwrap();
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    rows.unwrap().map(Result::unwrap).collect()
}

/// A database of today's kind that was made before upstream let them shrink by
/// themselves is written anew too. A turn of a thread that was deleted, which
/// recovery passes over, does not stand in the way.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_database_of_the_newer_generation_is_written_anew() {
    let home = Home::at(HEAD).await;
    let db = home.database();
    load(&db);
    db.execute_batch(
        "DELETE FROM orchestration_v2_projection_messages
           WHERE message_id = 'parity-message-first';
         INSERT INTO orchestration_v2_message_search (rowid, text)
           SELECT rowid, json_extract(payload_json, '$.text')
           FROM orchestration_v2_projection_messages;
         UPDATE orchestration_v2_projection_threads SET deleted_at = updated_at,
           payload_json = json_set(payload_json, '$.deletedAt', updated_at)
           WHERE thread_id = 'parity-asking';
         PRAGMA journal_mode = DELETE; PRAGMA auto_vacuum = NONE; VACUUM;",
    )
    .unwrap();
    let kept = found(&db);
    assert!(kept.len() > 2, "{kept:?}");
    drop(db);
    let before = contents(&home.from());

    // The file of the copy before it is written anew.
    let copied = Arc::new(Mutex::new(None));
    let progress = {
        let (copied, to) = (copied.clone(), home.to());
        move |what: &str| {
            if !what.starts_with("Rewriting") {
                return;
            }
            let entries = std::fs::read_dir(&to).unwrap();
            let staging = entries.map(|entry| entry.unwrap().path()).next().unwrap();
            let database = std::fs::metadata(staging.join("statev2.sqlite")).unwrap();
            *copied.lock().unwrap() = Some(database.ino());
        }
    };

    home.import_hearing(Box::new(progress)).await.unwrap();

    // A new file has taken its place. Rewritten where it is, it would need room
    // in the temporary folder that nobody counted.
    let copied = copied.lock().unwrap().unwrap();
    let database = home.to().join("userdata/statev2.sqlite");
    assert_ne!(std::fs::metadata(database).unwrap().ino(), copied);
    let db = home.imported();
    let pragma = |name: &str| -> i64 {
        db.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!((pragma("auto_vacuum"), pragma("freelist_count")), (2, 0));
    assert_eq!(found(&db), kept);
    let left: Vec<_> = std::fs::read_dir(home.to().join("userdata"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().contains("sqlite"))
        .filter(|name| name != "statev2.sqlite")
        .filter(|name| !name.to_string_lossy().starts_with("statev2.sqlite-"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(contents(&home.from()) == before, "the source changed");
}

/// An app of the first generation run again after the upgrade: what it made
/// since is in `state.sqlite` alone, and stays there.
#[tokio::test(flavor = "multi_thread")]
async fn threads_that_only_the_older_database_has_are_said_and_left() {
    let home = Home::at(HEAD).await;
    let thread = |id: &str, deleted: &str| {
        format!(
            "INSERT INTO projection_threads
               (thread_id, project_id, title, model_selection_json, created_at, updated_at,
                deleted_at)
             VALUES ('{id}', 'p', 'Made up', '{{\"instanceId\":\"codex\",\"model\":\"m\"}}',
                     '2026-07-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z', {deleted});"
        )
    };
    home.database()
        .execute_batch(&thread("both", "NULL"))
        .unwrap();
    let state = home.state();
    std::fs::copy(state.join("statev2.sqlite"), state.join("state.sqlite")).unwrap();
    let older = Connection::open(state.join("state.sqlite")).unwrap();
    older
        .execute_batch(
            &[
                thread("after", "NULL"),
                thread("thrown-away", "'2026-07-02'"),
            ]
            .concat(),
        )
        .unwrap();
    drop(older);
    let before = contents(&home.from());

    let report = home.import().await.unwrap();

    assert_eq!((report.only_older, report.older_unread), (1, false));
    assert_eq!(report.threads, 1);
    let said = report.to_string();
    assert!(said.contains("userdata/state.sqlite, has: 1."), "{said}");
    let ids: i64 = home
        .imported()
        .query_row("SELECT COUNT(*) FROM projection_threads", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(ids, 1);
    assert!(contents(&home.from()) == before, "the source changed");

    // One that cannot be read holds up nothing.
    home.write("from/userdata/state.sqlite", "not a database");
    let report = home.import_with(true).await.unwrap();
    assert_eq!((report.only_older, report.older_unread), (0, true));
}

/// A title of bytes: the conversion at the first start leaves such a row out.
#[tokio::test(flavor = "multi_thread")]
async fn threads_that_will_not_be_listed_are_not_counted() {
    let home = Home::at(HEAD).await;
    home.database()
        .execute_batch(
            "INSERT INTO projection_threads
               (thread_id, project_id, title, model_selection_json, created_at, updated_at)
             VALUES
               ('good', 'p', 'Made up', '{\"instanceId\":\"codex\",\"model\":\"m\"}',
                '2026-07-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z'),
               ('bad', 'p', X'00FF', '{\"instanceId\":\"codex\",\"model\":\"m\"}',
                '2026-07-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z');",
        )
        .unwrap();
    let report = home.import().await.unwrap();
    assert_eq!((report.threads, report.unreadable_old_threads), (1, 1));
    let said = report.to_string();
    assert!(said.contains("1 threads"), "{said}");
    assert!(said.contains("will not be listed: 1."), "{said}");
}
