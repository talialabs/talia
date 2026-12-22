//! The copy from before a database is migrated.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::mpsc;

use talia_store::rusqlite::{Connection, OpenFlags};
use talia_store::{HEAD, Store};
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
