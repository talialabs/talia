//! What keeps the database from before 0.1.0, on a pair made as a person's is:
//! an old database that talia itself moved to the new one.

use std::fs;
use std::io::{Seek as _, SeekFrom, Write as _};

use talia_store::rusqlite::{Connection, params_from_iter};
use talia_store::{DoctorError, LegacyOnly, Options, StateDir, Store, inspect};
use talia_store::{compact, remove_legacy_database};
use tempfile::TempDir;

/// The last migration of before 0.1.0.
const OLD: u32 = 54;

/// A row with these values, and `x` wherever the table insists on one.
fn add(conn: &Connection, table: &str, values: &[(&str, &str)]) {
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info(?1) WHERE \"notnull\" AND dflt_value IS NULL")
        .unwrap()
        .query_map([table], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut row: Vec<(&str, &str)> = values.to_vec();
    for column in &columns {
        if !values.iter().any(|(name, _)| name == column) {
            row.push((column, "x"));
        }
    }
    let names: Vec<&str> = row.iter().map(|(name, _)| *name).collect();
    let marks = vec!["?"; row.len()].join(", ");
    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO {table} ({}) VALUES ({marks})",
            names.join(", ")
        ),
        params_from_iter(row.iter().map(|(_, value)| value)),
    )
    .unwrap();
}

fn message(conn: &Connection, id: &str) {
    let values = [("message_id", id), ("thread_id", "t"), ("role", "user")];
    add(conn, "projection_thread_messages", &values);
}

async fn open(state: &StateDir, through: Option<u32>) -> Store {
    let mut options = Options::new(state.clone());
    if let Some(through) = through {
        options.migrate_through = through;
    }
    Store::open(options).await.unwrap()
}

/// A project with a thread and its message in the old database, and the new one
/// that was made from it.
async fn moved() -> (TempDir, StateDir) {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    open(&state, Some(OLD)).await.close().await;
    {
        let conn = Connection::open(state.database()).unwrap();
        let project = [("project_id", "p"), ("scripts_json", "[]")];
        add(&conn, "projection_projects", &project);
        let thread = [("thread_id", "t"), ("project_id", "p")];
        add(&conn, "projection_threads", &thread);
        message(&conn, "m");
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
    }
    fs::rename(state.database(), state.legacy_database()).unwrap();
    open(&state, None).await.close().await;
    // What the server makes of the old thread when it takes it over.
    let conn = Connection::open(state.database()).unwrap();
    let thread = [("thread_id", "t"), ("project_id", "p")];
    add(&conn, "orchestration_v2_projection_threads", &thread);
    drop(conn);
    (directory, state)
}

fn old(state: &StateDir) -> Connection {
    Connection::open(state.legacy_database()).unwrap()
}

/// The removal is refused and the old database stays.
fn kept(state: &StateDir) -> DoctorError {
    let before = fs::read(state.legacy_database()).unwrap();
    let refused = remove_legacy_database(state).unwrap_err();
    assert_eq!(fs::read(state.legacy_database()).unwrap(), before);
    refused
}

#[tokio::test]
async fn an_old_database_that_holds_nothing_more_is_removed() {
    let (_directory, state) = moved().await;
    let found = inspect(&state).unwrap().legacy_only.unwrap().unwrap();
    assert_eq!(found, LegacyOnly::default());
    remove_legacy_database(&state).unwrap();
    assert!(!state.legacy_database().exists());
}

#[tokio::test]
async fn a_message_from_after_the_move_keeps_the_old_database() {
    let (_directory, state) = moved().await;
    // An old version goes on in the thread both know.
    message(&old(&state), "later");
    let found = inspect(&state).unwrap().legacy_only.unwrap().unwrap();
    assert_eq!(found.messages, 1);
    let refused = kept(&state);
    assert!(
        refused.to_string().contains("Messages missing: 1."),
        "{refused}"
    );
    // So does one that was changed.
    old(&state)
        .execute_batch("UPDATE projection_thread_messages SET updated_at = 'y'")
        .unwrap();
    let found = inspect(&state).unwrap().legacy_only.unwrap().unwrap();
    assert_eq!(found.messages, 2);
}

#[tokio::test]
async fn an_old_database_with_threads_of_the_new_format_is_kept() {
    let (_directory, state) = moved().await;
    old(&state)
        .execute_batch("CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT)")
        .unwrap();
    let refused = kept(&state);
    assert!(matches!(refused, DoctorError::NewFormat), "{refused:?}");
}

#[tokio::test]
async fn an_old_database_that_cannot_be_compared_is_kept() {
    let (_directory, state) = moved().await;
    old(&state)
        .execute_batch("DROP TABLE projection_thread_messages")
        .unwrap();
    let refused = kept(&state);
    assert!(matches!(refused, DoctorError::Compare(_)), "{refused:?}");
}

#[tokio::test]
async fn a_damaged_current_database_keeps_the_old_one() {
    let (_directory, state) = moved().await;
    // The pages at the end belong to what was written last, which neither the
    // migration history nor the comparison reads.
    let conn = Connection::open(state.database()).unwrap();
    conn.execute_batch(
        "CREATE TABLE filler (text TEXT);\
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)\
         INSERT INTO filler SELECT hex(zeroblob(100)) FROM n;\
         PRAGMA wal_checkpoint(TRUNCATE)",
    )
    .unwrap();
    let page: i64 = conn
        .query_row("PRAGMA page_size", [], |row| row.get(0))
        .unwrap();
    drop(conn);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(state.database())
        .unwrap();
    file.seek(SeekFrom::End(-4 * page)).unwrap();
    file.write_all(&vec![0xa5; 4 * usize::try_from(page).unwrap()])
        .unwrap();
    drop(file);
    let refused = kept(&state);
    assert!(
        matches!(refused, DoctorError::CurrentDamaged(_)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn an_old_database_in_use_is_not_blamed_on_the_talia_server() {
    let (_directory, state) = moved().await;
    let held = old(&state);
    held.execute_batch("SELECT COUNT(*) FROM projection_threads")
        .unwrap();
    let server = open(&state, None).await;
    let refused = kept(&state);
    assert!(matches!(refused, DoctorError::LegacyInUse), "{refused:?}");
    assert!(!refused.to_string().contains("talia server"), "{refused}");
    // The rewrite is what the running server holds back.
    assert!(matches!(compact(&state), Err(DoctorError::InUse)));
    server.close().await;
}
