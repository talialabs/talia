//! The database of an app that is newer than this talia: what it added stays
//! out of the copy, which then is as talia's own; what it changed refuses.

use serde_json::Value;
use talia_import::{Error, Newer};
use talia_store::rusqlite::Connection;
use talia_store::{HEAD, Options, StateDir, Store};

use crate::busy::load;
use crate::dump::dump;
use crate::home::{Home, changed, contents};
use crate::unreadable::listed;

fn later(db: &Connection, changes: &str) {
    db.execute_batch(changes).unwrap();
    for (id, name) in [(HEAD + 1, "Later"), (HEAD + 2, "LaterStill")] {
        db.execute(
            "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (?1, ?2)",
            (id, name),
        )
        .unwrap();
    }
}

/// A newer app that dropped something talia reads.
pub(crate) fn changed_too_much(db: &Connection) {
    db.execute_batch("ALTER TABLE scheduled_tasks RENAME COLUMN prompt TO words;")
        .unwrap();
    db.execute(
        "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (?1, 'Later')",
        [HEAD + 1],
    )
    .unwrap();
}

/// Everything that a newer version did up to now, and what it may do next.
const ADDED: &str = "
    CREATE INDEX later_idx ON orchestration_v2_projection_threads (deleted_at);
    DROP INDEX orchestration_v2_projection_threads_active_shell_idx;
    CREATE INDEX orchestration_v2_projection_threads_active_shell_idx
      ON orchestration_v2_projection_threads (thread_id);
    CREATE TABLE later_releases (name TEXT PRIMARY KEY);
    INSERT INTO later_releases VALUES ('one');
    CREATE TABLE later_empty (name TEXT);
    CREATE VIEW later_view AS SELECT thread_id FROM orchestration_v2_projection_threads;
    ALTER TABLE orchestration_v2_projection_messages ADD COLUMN mood TEXT;
    UPDATE orchestration_v2_projection_messages SET mood = 'glad';
    ALTER TABLE orchestration_events ADD COLUMN place TEXT;
    ALTER TABLE scheduled_tasks ADD COLUMN created_from_json TEXT;
    DROP TRIGGER orchestration_v2_message_search_update;
    CREATE TRIGGER orchestration_v2_message_search_update
      AFTER UPDATE ON orchestration_v2_projection_messages BEGIN SELECT RAISE(ABORT, 'no'); END;
    CREATE TRIGGER later_trigger AFTER INSERT ON orchestration_events
      BEGIN SELECT RAISE(ABORT, 'no'); END;";

/// The rows and the search of the database that an import made, and its schema
/// without the order in which it was written.
async fn copied(home: &Home) -> Value {
    let state = StateDir::new(home.to().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    let mut found = dump(&store).await;
    store.close().await;
    let schema = found["schema"].as_array_mut().unwrap();
    schema.sort_by_key(ToString::to_string);
    // SQLite's own list of numbers, by name: where a row lies in it is nobody's.
    for row in found["tables"]["sqlite_sequence"].as_array_mut().unwrap() {
        let said = row.as_str().unwrap().split_once('|').unwrap().1.to_owned();
        *row = said.into();
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn the_copy_is_the_one_of_a_database_that_talia_knows() {
    let same = Home::at(HEAD).await;
    load(&same.database());
    let home = Home::at(HEAD).await;
    load(&home.database());
    // The number of the last event stays taken, also when that event is gone.
    let last = "SELECT seq FROM sqlite_sequence WHERE name = 'orchestration_events'";
    for db in [same.database(), home.database()] {
        db.execute_batch("UPDATE sqlite_sequence SET seq = seq + 7;")
            .unwrap();
    }
    same.import().await.unwrap();
    later(&home.database(), ADDED);
    let before = contents(&home.from());
    let report = home.import().await.unwrap();
    assert!(changed(&before, &contents(&home.from())).is_empty());
    assert_eq!(
        report.newer,
        Some(Newer {
            migration: HEAD + 2,
            left_out: vec![
                "later_releases".to_owned(),
                "orchestration_v2_projection_messages.mood".to_owned(),
            ],
        })
    );
    assert_eq!(report.unreadable, []);
    let told = report.to_string();
    assert!(told.contains("newer than this talia"), "{told}");
    assert!(told.contains("later_releases, "), "{told}");

    let taken: i64 = home
        .imported()
        .query_row(last, [], |row| row.get(0))
        .unwrap();
    let source: i64 = home
        .database()
        .query_row(last, [], |row| row.get(0))
        .unwrap();
    assert!(taken >= source, "{taken} after {source}");
    let (known, fitted) = (copied(&same).await, copied(&home).await);
    for part in ["schema", "tables", "search"] {
        let (known, fitted) = (&known[part], &fitted[part]);
        if let (Some(known), Some(fitted)) = (known.as_object(), fitted.as_object()) {
            for (name, rows) in known {
                assert_eq!(&fitted[name], rows, "{part} {name}");
            }
        }
        assert_eq!(known, fitted, "{part}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_what_talia_reads_refuses_by_name() {
    for (change, told) in [
        ("DROP TABLE task_folders;", "the table task_folders is gone"),
        (
            "ALTER TABLE scheduled_tasks RENAME COLUMN prompt TO words;",
            "the column scheduled_tasks.prompt is gone",
        ),
        (
            "ALTER TABLE scheduled_tasks RENAME COLUMN prompt TO words;
             ALTER TABLE scheduled_tasks ADD COLUMN prompt INTEGER;",
            "the column scheduled_tasks.prompt is another one",
        ),
    ] {
        let home = Home::at(HEAD).await;
        later(&home.database(), change);
        let error = home.import().await.unwrap_err();
        let Error::TooNew { changed, .. } = &error else {
            panic!("{error}")
        };
        assert_eq!(changed, told);
        assert!(!home.to().exists(), "{told}: something was left");
    }
}

/// A word in a record that only the newer app knows.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_cannot_be_read_is_named_also_at_rest() {
    let home = Home::at(HEAD).await;
    let db = home.database();
    load(&db);
    home.import().await.unwrap();
    let all = listed(&home).await;
    let thread: String = db
        .query_row(
            "SELECT thread_id FROM orchestration_v2_projection_runs WHERE status = 'completed'
             ORDER BY thread_id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "UPDATE orchestration_v2_projection_messages
         SET payload_json = json_set(payload_json, '$.role', 'oracle') WHERE thread_id = ?1",
        [&thread],
    )
    .unwrap();
    later(&db, "");
    drop(db);
    std::fs::remove_dir_all(home.to()).unwrap();
    let report = home.import().await.unwrap();
    let named: Vec<&str> = { report.unreadable.iter() }
        .map(|thread| thread.id.as_str())
        .collect();
    assert_eq!(named, [thread.as_str()]);
    assert_eq!(report.unreadable[0].records, "one of its messages");
    let left_out = usize::from(report.unreadable[0].left_out);
    assert_eq!(listed(&home).await.len(), all.len() - left_out);
}
