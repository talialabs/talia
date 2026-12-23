use std::fs;
use std::os::unix::fs::PermissionsExt;

use talia_store::{Error, HEAD, StateDir, Store, is_owner_lock_held};
use tempfile::TempDir;

use crate::{open, open_at, options};

#[tokio::test]
async fn one_server_owns_a_state_directory() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    assert!(!is_owner_lock_held(&state).unwrap());
    let store = open(&directory).await;
    assert!(is_owner_lock_held(&state).unwrap());
    let error = open_at(&directory, HEAD).await.err().unwrap();
    assert!(matches!(error, Error::ServerAlreadyRunning(_)), "{error}");
    assert!(store.owns_database());

    store.close().await;
    assert!(!is_owner_lock_held(&state).unwrap());
    // The lock file is never removed, and closing left no write-ahead log.
    assert!(state.owner_lock().exists());
    assert!(!directory.path().join("statev2.sqlite-wal").exists());
    open(&directory).await.close().await;
}

#[tokio::test]
async fn a_store_beside_the_owner_makes_and_migrates_nothing() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    assert!(Store::beside(state.clone()).await.is_err());
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);

    open_at(&directory, HEAD - 1).await.unwrap().close().await;
    let database = directory.path().join("statev2.sqlite");
    let before = fs::read(&database).unwrap();
    let error = Store::beside(state.clone()).await.err().unwrap();
    assert!(matches!(error, Error::Migration(_)), "{error}");
    assert_eq!(fs::read(&database).unwrap(), before);

    let owner = open(&directory).await;
    let second = Store::beside(state.clone()).await.unwrap();
    second.close().await;
    assert!(owner.owns_database());
    assert!(is_owner_lock_held(&state).unwrap());
    owner.close().await;
}

#[tokio::test]
async fn notices_a_replaced_lock_file() {
    let directory = TempDir::new().unwrap();
    let state = StateDir::new(directory.path());
    let store = open(&directory).await;
    fs::rename(state.owner_lock(), directory.path().join("moved")).unwrap();
    assert!(!store.owns_database());
    fs::write(state.owner_lock(), "").unwrap();
    assert!(!store.owns_database());
}

#[tokio::test]
async fn protects_the_state_directory_and_names_the_machine() {
    let directory = TempDir::new().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let claims = directory.path().join("server-owner-machines");
    fs::create_dir(&claims).unwrap();
    fs::write(claims.join("gone@elsewhere.sqlite"), "").unwrap();

    let mut options = options(&directory);
    options.hostname = Some("build box/1".to_owned());
    let store = Store::open(options).await.unwrap();

    let mode = fs::metadata(directory.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    // Which machine owns a home is said on Linux only, as upstream says it
    // (`serverOwnerMachine.ts`): elsewhere a claim is left as it is.
    if !cfg!(target_os = "linux") {
        assert!(claims.join("gone@elsewhere.sqlite").exists());
        store.close().await;
        return;
    }
    let names: Vec<String> = fs::read_dir(&claims)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        // SQLite may keep a journal beside the claim while it is held.
        .filter(|name| !name.ends_with("-journal"))
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].ends_with("@build_box_1.sqlite"), "{names:?}");
    store.close().await;
}
