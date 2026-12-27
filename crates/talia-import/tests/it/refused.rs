//! An import that is refused, or that fails, leaves the disk as it was: an
//! empty `~/.talia` of its own would be in the way of what comes next.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use talia_import::{Error, Import, Progress};
use talia_store::{HEAD, OwnerLock, StateDir};

use crate::home::{Home, env};
use crate::newer::changed_too_much;

/// Every file and folder below `root`.
fn paths(root: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            }
            found.insert(entry.path());
        }
    }
    found
}

/// Imports into `to`, which must fail and change nothing.
async fn refused_hearing(home: &Home, to: &Path, progress: Progress) -> Error {
    let before = paths(&home.path(""));
    let import = Import {
        from: home.from(),
        to: to.to_owned(),
        replace: false,
    };
    let error = talia_import::import(import, &env(), progress)
        .await
        .unwrap_err();
    assert_eq!(paths(&home.path("")), before, "after: {error}");
    error
}

async fn refused(home: &Home, to: &Path) -> Error {
    refused_hearing(home, to, Box::new(|_| {})).await
}

/// A folder that is not there, one whose parents are not there either, and an
/// empty one that is there.
fn targets(home: &Home) -> [PathBuf; 3] {
    fs::create_dir_all(home.path("there")).unwrap();
    [
        home.path("new"),
        home.path("deep/er/new"),
        home.path("there"),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_source() {
    let home = Home::bare();
    for to in targets(&home) {
        let error = refused(&home, &to).await;
        assert!(matches!(error, Error::NoSource(_)), "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_is_no_database() {
    let home = Home::bare();
    home.write("from/userdata/statev2.sqlite", "This is not a database.");
    for to in targets(&home) {
        let error = refused(&home, &to).await;
        assert!(matches!(error, Error::NotADatabase(..)), "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_from_a_newer_version() {
    let home = Home::at(HEAD).await;
    changed_too_much(&home.database());
    for to in targets(&home) {
        let error = refused(&home, &to).await;
        assert!(matches!(error, Error::TooNew { .. }), "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_a_crash_left_unreadable() {
    let home = Home::at(HEAD).await;
    let writer = home.database();
    writer
        .execute_batch("PRAGMA wal_autocheckpoint = 0; CREATE TABLE kept (value TEXT);")
        .unwrap();
    let left = tempfile::tempdir().unwrap();
    for name in ["statev2.sqlite", "statev2.sqlite-wal"] {
        fs::copy(home.state().join(name), left.path().join(name)).unwrap();
    }
    drop(writer);
    for name in ["statev2.sqlite", "statev2.sqlite-wal"] {
        fs::copy(left.path().join(name), home.state().join(name)).unwrap();
    }
    for to in targets(&home) {
        let error = refused(&home, &to).await;
        assert!(matches!(error, Error::NeedsRecovery(_)), "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_of_the_source_itself() {
    let home = Home::at(HEAD).await;
    for to in [home.path("from/copy/of/it"), home.from(), home.path("")] {
        let error = refused(&home, &to).await;
        assert!(matches!(error, Error::Overlap(_)), "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_room_on_the_disk() {
    let home = Home::at(HEAD).await;
    if talia_store::can_share_blocks(&home.path("")) {
        // There an attachment takes no room.
        return;
    }
    // Larger than any disk, and holds nothing.
    home.write("from/userdata/attachments/huge", "");
    let huge = home.state().join("attachments/huge");
    let file = fs::OpenOptions::new().write(true).open(&huge).unwrap();
    file.set_len(1 << 43).unwrap();
    fs::set_permissions(&huge, fs::Permissions::from_mode(0o000)).unwrap();
    for to in targets(&home) {
        let error = refused(&home, &to).await;
        assert!(matches!(error, Error::NoSpace(_)), "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn beside_another_import() {
    let home = Home::at(HEAD).await;
    fs::create_dir(home.path("there")).unwrap();
    // As the other import holds it.
    let other = fs::File::open(home.path("there")).unwrap();
    other.try_lock().unwrap();
    let error = refused(&home, &home.path("there")).await;
    assert!(matches!(error, Error::Importing(_)), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn into_a_folder_with_something_in_it() {
    let home = Home::at(HEAD).await;
    home.write("there/mine", "mine");
    let error = refused(&home, &home.path("there")).await;
    assert!(matches!(error, Error::NotEmpty(_)), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn into_a_folder_that_a_server_is_on() {
    let home = Home::at(HEAD).await;
    fs::create_dir_all(home.path("there/userdata")).unwrap();
    let state = StateDir::new(home.path("there/userdata"));
    let lock = OwnerLock::acquire(&state).unwrap();
    let import = Import {
        from: home.from(),
        to: home.path("there"),
        replace: true,
    };
    let before = paths(&home.path(""));
    let error = talia_import::import(import, &env(), Box::new(|_| {}))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::InUse(_)), "{error}");
    assert_eq!(paths(&home.path("")), before);
    drop(lock);
}

/// Takes the source away once the copy begins, so that the import fails with
/// its folders made.
fn losing_the_source(home: &Home) -> Progress {
    let database = home.state().join("statev2.sqlite");
    Box::new(move |what| {
        if what.starts_with("Copying the database") {
            fs::rename(&database, database.with_extension("gone")).unwrap();
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_fails_half_way() {
    let home = Home::at(HEAD).await;
    let [database, gone] = ["statev2.sqlite", "statev2.gone"].map(|name| home.state().join(name));
    for to in targets(&home) {
        let before = paths(&home.path(""));
        let import = Import {
            from: home.from(),
            to,
            replace: false,
        };
        let error = talia_import::import(import, &env(), losing_the_source(&home))
            .await
            .unwrap_err();
        let is_said = matches!(error, Error::File { .. } | Error::Copy { .. });
        assert!(is_said, "{error}");
        fs::rename(&gone, &database).unwrap();
        assert_eq!(paths(&home.path("")), before, "after: {error}");
    }
}

/// Only empty folders go.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_it_made_stays_once_something_else_is_in_it() {
    let home = Home::at(HEAD).await;
    let to = home.path("deep/new");
    let mine = to.join("mine");
    let lose = losing_the_source(&home);
    let progress: Progress = Box::new({
        let mine = mine.clone();
        move |what| {
            if what.starts_with("Copying the database") {
                fs::write(&mine, "mine").unwrap();
            }
            lose(what);
        }
    });
    let import = Import {
        from: home.from(),
        to: to.clone(),
        replace: false,
    };
    talia_import::import(import, &env(), progress)
        .await
        .unwrap_err();
    let left = paths(&home.path("deep"));
    assert_eq!(left, BTreeSet::from([to, mine]));
}
