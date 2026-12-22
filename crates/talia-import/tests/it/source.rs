//! What can be imported, and that reading it leaves no trace.

use talia_import::{Error, OLDEST};
use talia_store::HEAD;
use talia_store::rusqlite::Connection;

use crate::home::{Home, contents};

fn latest(conn: &Connection) -> u32 {
    let sql = "SELECT MAX(migration_id) FROM effect_sql_migrations";
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_database_is_upgraded_in_the_copy_only() {
    let home = Home::at(OLDEST).await;
    let before = contents(&home.from());
    let report = home.import().await.unwrap();
    assert_eq!(report.migrations, (OLDEST, HEAD));
    assert_eq!(latest(&home.imported()), HEAD);
    assert!(contents(&home.from()) == before, "the source changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn too_old_too_new_and_nothing_are_refused() {
    let home = Home::at(OLDEST - 1).await;
    let before = contents(&home.path(""));
    let error = home.import().await.unwrap_err();
    assert!(matches!(error, Error::TooOld { .. }), "{error}");
    assert!(
        error
            .to_string()
            .contains("database migration 163; talia imports 164 to")
    );
    assert!(
        contents(&home.path("")) == before,
        "a refusal left something"
    );

    let home = Home::at(HEAD).await;
    let next = HEAD + 1;
    home.database()
        .execute(
            "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (?1, 'Later')",
            [next],
        )
        .unwrap();
    let error = home.import().await.unwrap_err();
    assert!(
        matches!(error, Error::TooNew { found, .. } if found == next),
        "{error}"
    );

    let home = Home::bare();
    assert!(matches!(
        home.import().await.unwrap_err(),
        Error::NoSource(_)
    ));
    home.write("from/userdata/state.sqlite", "");
    let error = home.import().await.unwrap_err();
    assert!(
        error.to_string().contains("of the first generation"),
        "{error}"
    );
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
