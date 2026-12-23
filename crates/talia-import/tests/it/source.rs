//! What can be imported, and that reading it leaves no trace.

use talia_import::Error;
use talia_store::HEAD;
use talia_store::rusqlite::Connection;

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
