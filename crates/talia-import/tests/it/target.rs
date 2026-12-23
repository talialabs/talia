//! Where the copy goes, and the files beside the database.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use talia_import::Error;
use talia_store::{HEAD, OwnerLock, StateDir};

use crate::home::{Home, contents};

#[tokio::test(flavor = "multi_thread")]
async fn files_that_belong_to_threads_come_along() {
    let home = Home::at(HEAD).await;
    for (name, text) in [
        ("attachments/thread-1-a.png", "picture"),
        ("attachments/nested/b.txt", "text"),
        ("themes/mine.json", "{}"),
        ("keybindings.json", "[]"),
        ("usage-scan-cache-v21.json", "{}"),
        ("usage-scan-cache-v21.json.changes", "{}"),
        ("usage-scan-cache-v18.json", "{}"),
        ("usage-antigravity-cache-v1.json", "{}"),
        ("usage-opencode-cache-v1.json", "{}"),
        ("usage-model-rates.json", "{}"),
        ("usage-summary-cache-v1.json", "never"),
        (
            "settings.json",
            r#"{"defaultTheme":"mine","storageCleanup":{"worktreeOnMerge":true}}"#,
        ),
        ("secrets/server-signing.bin", "never"),
        ("environment-id", "never"),
        ("anonymous-id", "never"),
        ("server-runtime.json", "never"),
        ("client-settings.json", "never"),
        ("logs/server.log", "never"),
    ] {
        home.write(&format!("from/userdata/{name}"), text);
    }
    home.write("from/caches/provider.json", "never");
    home.write("from/worktrees/repo/tree/file", "never");
    let report = home.import().await.unwrap();

    let state = home.to().join("userdata");
    let copied = contents(&home.to());
    let names: Vec<&str> = copied
        .keys()
        .map(|path| {
            path.strip_prefix(&state)
                .map_or("?", |path| path.to_str().unwrap())
        })
        .collect();
    assert_eq!(
        names,
        [
            // The state folder itself.
            "",
            "attachments",
            "attachments/nested",
            "attachments/nested/b.txt",
            "attachments/thread-1-a.png",
            "imported.json",
            "keybindings.json",
            "settings.json",
            "statev2.sqlite",
            "themes",
            "themes/mine.json",
            "usage-antigravity-cache-v1.json",
            "usage-model-rates.json",
            "usage-opencode-cache-v1.json",
            "usage-scan-cache-v18.json",
            "usage-scan-cache-v21.json",
            "usage-scan-cache-v21.json.changes",
        ]
    );
    assert!(!copied.values().flatten().any(|bytes| bytes == b"never"));
    assert_eq!(report.attachments, 2);
    let settings = std::fs::read(state.join("settings.json")).unwrap();
    let settings: Value = serde_json::from_slice(&settings).unwrap();
    assert_eq!(settings, serde_json::json!({"defaultTheme": "mine"}));
    assert_eq!(report.reset_settings.len(), 1);
    let left_out: Vec<&str> = report.left_out.iter().map(|(name, _)| *name).collect();
    assert_eq!(left_out, ["userdata/client-settings.json", "worktrees"]);
    let mode = std::fs::metadata(&state).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);

    // Two files, not one with two names.
    let one = home.path("from/userdata/attachments/thread-1-a.png");
    let other = state.join("attachments/thread-1-a.png");
    let inode = |path| std::fs::metadata(path).unwrap().ino();
    assert_ne!(inode(one), inode(other));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_target_with_something_in_it_is_kept() {
    let home = Home::at(HEAD).await;
    home.write("to/userdata/settings.json", "mine");
    home.write("to/worktrees/repo/tree/file", "work");
    let before = contents(&home.to());
    assert!(matches!(
        home.import().await.unwrap_err(),
        Error::NotEmpty(_)
    ));
    assert!(contents(&home.to()) == before);

    let lock = OwnerLock::acquire(&StateDir::new(home.to().join("userdata"))).unwrap();
    let error = home.import_with(true).await.unwrap_err();
    assert!(matches!(error, Error::InUse(_)), "{error}");
    drop(lock);

    let report = home.import_with(true).await.unwrap();
    let backup = report.backup.unwrap();
    assert_eq!(backup, home.to().join("userdata.backup-20261223T042640"));
    assert_eq!(
        std::fs::read(backup.join("settings.json")).unwrap(),
        b"mine"
    );
    // Registered in its repository under this path.
    assert_eq!(
        std::fs::read(home.path("to/worktrees/repo/tree/file")).unwrap(),
        b"work"
    );
    assert!(home.to().join("userdata/statev2.sqlite").exists());
}

/// A service that starts again meanwhile would go on in the backup.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_starts_on_what_is_being_replaced() {
    let home = Home::at(HEAD).await;
    home.write("to/userdata/settings.json", "mine");
    let state = StateDir::new(home.to().join("userdata"));
    let started = Arc::new(Mutex::new(Vec::new()));
    let progress = {
        let (state, started) = (state.clone(), started.clone());
        move |_: &str| {
            let lock = OwnerLock::acquire(&state);
            started.lock().unwrap().push(lock.is_ok());
        }
    };
    home.run(true, Box::new(progress)).await.unwrap();
    let started = started.lock().unwrap();
    assert!(
        !started.is_empty() && !started.contains(&true),
        "{started:?}"
    );
    // On the new data it can.
    OwnerLock::acquire(&state).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_import_leaves_the_target_as_it_was() {
    let home = Home::at(HEAD).await;
    home.write("to/userdata/settings.json", "mine");
    // A talia has been here.
    drop(OwnerLock::acquire(&StateDir::new(home.to().join("userdata"))).unwrap());
    // Not a file: the import fails when the database is done already.
    home.write("from/userdata/settings.json/file", "");
    let before = contents(&home.to());
    let error = home.import_with(true).await.unwrap_err();
    assert!(matches!(error, Error::File { .. }), "{error}");
    assert!(contents(&home.to()) == before, "the target changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_killed_import_left_is_not_in_the_way() {
    let home = Home::at(HEAD).await;
    home.write(
        "to/userdata.importing-20261201T000000/statev2.sqlite",
        "half",
    );
    home.import().await.unwrap();
    let entries = std::fs::read_dir(home.to()).unwrap();
    let names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["userdata"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_home_is_not_imported_into_itself() {
    let home = Home::at(HEAD).await;
    let link = home.path("link");
    std::os::unix::fs::symlink(home.from(), &link).unwrap();
    for to in [
        home.from(),
        home.path("from/copy"),
        home.path(""),
        link.join("copy"),
    ] {
        let import = talia_import::Import {
            from: home.from(),
            to: to.clone(),
            replace: true,
        };
        let env = crate::home::env();
        let result = talia_import::import(import, &env, Box::new(|_| {})).await;
        assert!(matches!(result, Err(Error::Overlap(_))), "{}", to.display());
    }
}
