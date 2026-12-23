//! The copy from before a database is migrated.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::mpsc;

use talia_store::rusqlite::{Connection, OpenFlags};
use talia_store::{
    Error, HEAD, OwnerLock, StateDir, Store, check_room_for_copy, kept, last_migration, put_back,
};
use tempfile::TempDir;

use crate::{open_at, options};

/// Opens as a server does, migrating through `at`; what was said of a copy.
async fn upgrade(directory: &TempDir, at: u32) -> Vec<String> {
    let (tell, told) = mpsc::channel();
    let mut options = options(directory);
    options.migrate_through = at;
    options.backup = Some(Box::new(move |what| tell.send(what.to_owned()).unwrap()));
    Store::open(options).await.unwrap().close().await;
    told.try_iter().collect()
}

fn copies(directory: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains(".before-"))
        .collect();
    names.sort();
    names
}

fn latest(directory: &TempDir, name: &str) -> u32 {
    let path = directory.path().join(name);
    let database = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    database
        .query_row(
            "SELECT MAX(migration_id) FROM effect_sql_migrations",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn an_existing_database_is_copied_before_it_is_migrated() {
    let directory = TempDir::new().unwrap();
    // Nothing to go back to, and then nothing to do.
    assert_eq!(upgrade(&directory, HEAD - 3).await, [""; 0]);
    assert_eq!(upgrade(&directory, HEAD - 3).await, [""; 0]);
    assert_eq!(copies(&directory), [""; 0]);

    let told = upgrade(&directory, HEAD - 2).await;
    let first = format!("statev2.sqlite.before-{}", HEAD - 2);
    assert_eq!(copies(&directory), std::slice::from_ref(&first));
    assert_eq!(latest(&directory, &first), HEAD - 3);
    assert_eq!(latest(&directory, "statev2.sqlite"), HEAD - 2);
    assert!(told[0].contains(&first), "{told:?}");
    assert!(told[1].contains("docs/running.md"), "{told:?}");
    let mode = std::fs::metadata(directory.path().join(&first))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    // A copy that was cut off goes, and only the newest two stay.
    let partial = format!("statev2.sqlite.before-{}.partial", HEAD - 1);
    std::fs::write(directory.path().join(&partial), "half").unwrap();
    upgrade(&directory, HEAD - 1).await;
    upgrade(&directory, HEAD).await;
    let kept = [HEAD - 1, HEAD].map(|id| format!("statev2.sqlite.before-{id}"));
    assert_eq!(copies(&directory), kept);
    assert_eq!(latest(&directory, &kept[1]), HEAD - 1);
}

#[tokio::test]
async fn nothing_is_copied_unless_asked() {
    let directory = TempDir::new().unwrap();
    open_at(&directory, HEAD - 1).await.unwrap().close().await;
    open_at(&directory, HEAD).await.unwrap().close().await;
    assert_eq!(copies(&directory), [""; 0]);
}

fn count_marks(directory: &TempDir) -> i64 {
    let database = Connection::open(directory.path().join("statev2.sqlite")).unwrap();
    let count = "SELECT COUNT(*) FROM sqlite_schema WHERE name = 'left_by_the_test'";
    database.query_row(count, [], |row| row.get(0)).unwrap()
}

/// What only the migrated database has.
fn mark(database: &Path) {
    let database = Connection::open(database).unwrap();
    database
        .execute_batch("CREATE TABLE left_by_the_test (x); INSERT INTO left_by_the_test VALUES (1)")
        .unwrap();
}

#[tokio::test]
async fn the_copy_is_put_back_and_the_migrated_database_kept() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    let database = state.database();
    assert_eq!(last_migration(&state).unwrap(), None);
    upgrade(&directory, HEAD - 3).await;
    upgrade(&directory, HEAD - 2).await;
    let before = kept(&state).unwrap();
    assert_eq!(before.len(), 1);
    // Two tries of a version that fails: each gets one migration further.
    upgrade(&directory, HEAD - 1).await;
    upgrade(&directory, HEAD).await;
    mark(&database);
    // As after a kill: with a log that is not in the file yet, and SQLite
    // itself is not there to tidy up.
    let writer = Connection::open(&database).unwrap();
    writer
        .execute_batch("INSERT INTO left_by_the_test VALUES (2)")
        .unwrap();
    let made: Vec<_> = kept(&state)
        .unwrap()
        .into_iter()
        .filter(|one| !before.contains(one))
        .collect();
    assert_eq!(made.len(), 2);

    // Not under a server, and not under any other program.
    let lock = OwnerLock::acquire(&state).unwrap();
    assert!(matches!(
        put_back(&state, &made),
        Err(Error::ServerAlreadyRunning(_))
    ));
    drop(lock);
    let refused = put_back(&state, &made).unwrap_err().to_string();
    assert!(refused.contains("Another program has"), "{refused}");
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD));
    assert_eq!(count_marks(&directory), 1);
    drop(writer);

    let aside = put_back(&state, &made).unwrap();
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 2));
    assert_eq!(count_marks(&directory), 0);
    let migrated = Connection::open(&aside).unwrap();
    let rows: i64 = migrated
        .query_row("SELECT COUNT(*) FROM left_by_the_test", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 2);
    drop(migrated);
    // The half migrated copy went and the first is in use. The one of an earlier update had made
    // room when there were three.
    let left = kept(&state).unwrap();
    assert_eq!(
        left.iter().map(|one| one.before).collect::<Vec<_>>(),
        [None]
    );
    assert_eq!(left[0].path, aside);

    // The older version goes on, and an update can be tried again.
    upgrade(&directory, HEAD - 2).await;
    upgrade(&directory, HEAD).await;
    assert_eq!(latest(&directory, "statev2.sqlite"), HEAD);
}

#[tokio::test]
async fn a_copy_that_is_not_older_is_not_put_back() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    upgrade(&directory, HEAD - 1).await;
    upgrade(&directory, HEAD).await;
    let made = kept(&state).unwrap();
    std::fs::copy(state.database(), &made[0].path).unwrap();
    let refused = put_back(&state, &made).unwrap_err().to_string();
    assert!(refused.contains("is not older"), "{refused}");
    assert!(put_back(&state, &[]).is_err());
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD));
    check_room_for_copy(&state).unwrap();
}
