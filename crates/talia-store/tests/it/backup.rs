//! The copy from before a database is migrated.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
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

/// The folder without links on the way: on a Mac the temporary one has some.
fn resolved(directory: &TempDir) -> PathBuf {
    directory.path().canonicalize().unwrap()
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
    // A version that fails half way, and fails again when it is started again.
    fail_after(&directory, HEAD - 1).await;
    fail_after(&directory, HEAD - 1).await;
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
        put_back(&state, &made, HEAD - 2),
        Err(Error::ServerAlreadyRunning(_))
    ));
    drop(lock);
    let refused = put_back(&state, &made, HEAD - 2).unwrap_err().to_string();
    assert!(refused.contains("Another program has"), "{refused}");
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 1));
    assert_eq!(count_marks(&directory), 1);
    drop(writer);

    let aside = put_back(&state, &made, HEAD - 2).unwrap().unwrap();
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
    // The half migrated copy went and the first is in use.
    let left = kept(&state).unwrap();
    assert_eq!(
        left.iter().map(|one| one.before).collect::<Vec<_>>(),
        [Some(HEAD - 2), None]
    );
    assert_eq!(left[1].path, aside);

    // The older version goes on. The next update fails too, and what the first one left stays.
    upgrade(&directory, HEAD - 2).await;
    let before = kept(&state).unwrap();
    upgrade(&directory, HEAD).await;
    let made = kept(&state).unwrap();
    let made: Vec<_> = made
        .into_iter()
        .filter(|one| !before.contains(one))
        .collect();
    let second = put_back(&state, &made, HEAD - 2).unwrap().unwrap();
    assert_eq!(
        second,
        resolved(&directory).join("statev2.sqlite.failed-update-2")
    );
    assert!(aside.exists());
    assert_eq!(kept(&state).unwrap().len(), 3);
    // After a power cut on the way it is only a second name.
    std::fs::hard_link(
        &database,
        directory.path().join("statev2.sqlite.failed-update-3"),
    )
    .unwrap();
    assert_eq!(kept(&state).unwrap().len(), 3);
}

/// Opens as a server does that dies when it has done `at`, with more to do.
async fn fail_after(directory: &TempDir, at: u32) {
    let mut options = options(directory);
    options.backup = Some(Box::new(|_| {}));
    options.migrate_through = at + 1;
    options.progress = Box::new(move |step| assert!(step.id <= at, "it dies here"));
    let opened = tokio::spawn(async move { Store::open(options).await.map(drop) });
    assert!(!matches!(opened.await, Ok(Ok(()))));
    assert_eq!(latest(directory, "statev2.sqlite"), at);
}

#[tokio::test]
async fn a_version_that_fails_half_way_does_not_push_out_the_copy_from_before() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    upgrade(&directory, HEAD - 5).await;
    upgrade(&directory, HEAD - 4).await;
    for at in [HEAD - 3, HEAD - 2, HEAD - 1] {
        fail_after(&directory, at).await;
    }
    // Then a repaired one gets through.
    upgrade(&directory, HEAD).await;
    assert!(!directory.path().join("statev2.sqlite.update").exists());
    let kept = kept(&state).unwrap();
    assert_eq!(
        kept.iter().map(|one| one.before).collect::<Vec<_>>(),
        [Some(HEAD - 3), Some(HEAD)]
    );
    assert_eq!(latest(&directory, &copies(&directory)[0]), HEAD - 4);
}

#[tokio::test]
async fn a_database_behind_a_link_is_put_back_there() {
    let directory = TempDir::new().unwrap();
    // Another file system, where there is one.
    let other = TempDir::new_in("/dev/shm").unwrap_or_else(|_| TempDir::new().unwrap());
    let state = StateDir::new(directory.path());
    upgrade(&directory, HEAD - 1).await;
    let real = other.path().join("big.sqlite");
    std::fs::copy(state.database(), &real).unwrap();
    std::fs::remove_file(state.database()).unwrap();
    std::os::unix::fs::symlink(&real, state.database()).unwrap();
    upgrade(&directory, HEAD).await;
    let made = kept(&state).unwrap();
    assert_eq!(made.len(), 1);
    let aside = put_back(&state, &made, HEAD - 1).unwrap().unwrap();
    assert_eq!(aside, resolved(&other).join("big.sqlite.failed-update"));
    assert!(state.database().is_symlink());
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 1));
}

#[tokio::test]
async fn a_database_that_did_not_change_stays_and_a_wrong_copy_is_not_taken() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    upgrade(&directory, HEAD - 1).await;
    upgrade(&directory, HEAD).await;
    let made = kept(&state).unwrap();
    // The first migration failed: there is a copy, and nothing to put back.
    assert_eq!(put_back(&state, &made, HEAD).unwrap(), None);
    for (made, last) in [(&made[..], HEAD - 2), (&[], HEAD - 1)] {
        let refused = put_back(&state, made, last).unwrap_err().to_string();
        assert!(refused.contains("no copy from before"), "{refused}");
    }
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD));
    check_room_for_copy(&state, 0).unwrap();
    // What is written before the copy counts too.
    let refused = check_room_for_copy(&state, u64::MAX).unwrap_err();
    assert!(refused.to_string().contains("free"), "{refused}");
}

#[tokio::test]
async fn the_copy_of_the_last_update_stays_when_the_clock_was_ahead_before() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    for at in [HEAD - 4, HEAD - 3, HEAD - 2] {
        upgrade(&directory, at).await;
    }
    let before = kept(&state).unwrap();
    assert_eq!(before.len(), 2);
    let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    for one in &before {
        let file = std::fs::File::options().write(true).open(&one.path);
        file.unwrap().set_modified(ahead).unwrap();
    }
    let before = kept(&state).unwrap();
    upgrade(&directory, HEAD - 1).await;
    let made = kept(&state).unwrap();
    let made: Vec<_> = made
        .into_iter()
        .filter(|one| !before.contains(one))
        .collect();
    put_back(&state, &made, HEAD - 2).unwrap().unwrap();
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 2));
}

/// Then what comes after is an update of its own.
#[tokio::test]
async fn a_version_that_goes_on_from_half_way_ends_the_update() {
    let directory = TempDir::new().unwrap();
    upgrade(&directory, HEAD - 3).await;
    fail_after(&directory, HEAD - 2).await;
    // One that knows no more than was done.
    upgrade(&directory, HEAD - 2).await;
    upgrade(&directory, HEAD).await;
    let kept = [HEAD - 2, HEAD - 1].map(|id| format!("statev2.sqlite.before-{id}"));
    assert_eq!(copies(&directory), kept);
}

/// Whoever updates again has that copy to go back to, not only the one from
/// before the update that was never finished.
#[tokio::test]
async fn an_update_after_one_that_ended_half_way_keeps_its_own_copy() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    upgrade(&directory, HEAD - 4).await;
    fail_after(&directory, HEAD - 3).await;
    fail_after(&directory, HEAD - 2).await;
    let before = kept(&state).unwrap();
    upgrade(&directory, HEAD).await;
    let copies = kept(&state).unwrap();
    assert_eq!(
        copies.iter().map(|one| one.before).collect::<Vec<_>>(),
        [Some(HEAD - 3), Some(HEAD - 1)]
    );
    let made: Vec<_> = copies
        .into_iter()
        .filter(|one| !before.contains(one))
        .collect();
    put_back(&state, &made, HEAD - 2).unwrap().unwrap();
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 2));
}

/// The copy from before an import into a database in use: whole, private, and
/// only the newest are kept, but for the one an unfinished import names.
#[tokio::test]
async fn a_database_in_use_is_copied_before_an_import() {
    let directory = TempDir::new().unwrap();
    upgrade(&directory, HEAD).await;
    mark(&directory.path().join("statev2.sqlite"));
    let store = Store::open(options(&directory)).await.unwrap();
    let state = StateDir::new(directory.path());
    let copy = |stamp: &'static str, keep: Vec<PathBuf>| {
        let (store, state) = (store.clone(), state.clone());
        async move { store.copy_before_import(&state, stamp, keep).await.unwrap() }
    };
    let first = copy("20261224T010203", vec![]).await;
    assert_eq!(
        first,
        resolved(&directory).join("statev2.sqlite.before-import-20261224T010203")
    );
    let rights = std::fs::metadata(&first).unwrap().permissions().mode();
    assert_eq!(rights & 0o777, 0o600);
    let marks: i64 = { Connection::open(&first).unwrap() }
        .query_row("SELECT count(*) FROM left_by_the_test", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(marks, 1);

    for stamp in ["20261224T020203", "20261224T030203", "20261224T040203"] {
        copy(stamp, vec![first.clone()]).await;
    }
    let of = |stamp: &str| format!("statev2.sqlite.before-import-20261224T{stamp}");
    assert_eq!(
        copies(&directory),
        [of("010203"), of("030203"), of("040203")]
    );
    copy("20261224T050203", vec![]).await;
    assert_eq!(copies(&directory), [of("040203"), of("050203")]);
    // Two within one second: the first is the one from before both.
    let second = copy("20261224T050203", vec![]).await;
    assert_eq!(copies(&directory), [of("050203"), of("050203x2")]);
    assert!(second.ends_with(of("050203x2")));
    store.close().await;
}
