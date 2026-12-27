//! Where the copy goes, and the files beside the database.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use talia_import::{Error, Import, SignIn};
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

/// The keys stay behind; what was set up with them does not, and the report
/// says which sign-ins to repeat.
#[tokio::test(flavor = "multi_thread")]
async fn issue_tracker_accounts_are_kept_without_their_keys() {
    let home = Home::at(HEAD).await;
    let project = |id: &str, title: &str, deleted: &str| {
        format!(
            "INSERT INTO projection_projects
               (project_id, title, workspace_root, scripts_json, created_at, updated_at,
                deleted_at)
             VALUES ('{id}', '{title}', '/nowhere/{title}', '[]', '2026-12-01', '2026-12-01',
                     {deleted});"
        )
    };
    let binding = |project: &str, tracker: &str, account: &str| {
        format!(
            "INSERT INTO issue_tracker_bindings
               (project_id, tracker, account_id, scope, additional_scopes, updated_at)
             VALUES ('{project}', '{tracker}', {account}, 'ENG', '[]', '2026-12-01');"
        )
    };
    let account = |tracker: &str, id: &str, created: &str| {
        format!(
            "INSERT INTO issue_tracker_accounts (tracker, account_id, created_at)
             VALUES ('{tracker}', '{id}', '{created}');"
        )
    };
    let rows = [
        project("p:app", "app", "NULL"),
        project("p:web", "web", "NULL"),
        project("p:api", "api", "NULL"),
        project("p:old", "old", "'2026-12-02'"),
        account("linear", "later", "2026-12-03"),
        account("linear", "earlier", "2026-12-02"),
        account("jira", "work", "2026-12-02"),
        binding("p:web", "linear", "NULL"),
        binding("p:app", "linear", "NULL"),
        binding("p:api", "linear", "'later'"),
        binding("p:old", "jira", "'work'"),
    ];
    home.database().execute_batch(&rows.concat()).unwrap();
    // As upstream's server names them (`tests/home/secret-names.mjs`).
    let files: Value =
        serde_json::from_str(include_str!("../fixtures/issue-tracker-secrets.json")).unwrap();
    let files: Vec<&str> = { files.as_array().unwrap().iter() }
        .map(|each| each["file"].as_str().unwrap())
        .collect();
    for name in &files {
        home.write(&format!("from/userdata/secrets/{name}"), "never");
    }
    let source = contents(&home.from());

    let report = home.import().await.unwrap();
    let sign_in = |tracker: &str, added, projects: &[&str]| SignIn {
        tracker: tracker.to_owned(),
        added,
        projects: projects.iter().map(|title| (*title).to_owned()).collect(),
    };
    assert_eq!(
        report.sign_ins,
        [
            sign_in("jira", None, &[]),
            sign_in("jira", Some(1), &[]),
            sign_in("linear", None, &["app", "web"]),
            sign_in("linear", Some(1), &[]),
            sign_in("linear", Some(2), &["api"]),
        ]
    );
    let said = report.to_string();
    assert!(said.contains("  Linear (read by app, web)\n"), "{said}");
    assert!(
        said.contains("  Linear, added account 2 (read by api)\n"),
        "{said}"
    );

    let db = home.imported();
    let count = |table: &str| -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        db.query_row(&sql, [], |row| row.get(0)).unwrap()
    };
    assert_eq!(count("issue_tracker_accounts"), 3);
    assert_eq!(count("issue_tracker_bindings"), 4);
    let secrets = home.to().join("userdata/secrets");
    for name in files {
        assert!(!secrets.join(name).exists(), "{name}");
    }
    assert_eq!(contents(&home.from()), source);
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

/// It would take the half made folder of the first for one that a killed import
/// left, and remove it.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_import_into_the_same_folder_is_refused() {
    let home = Home::at(HEAD).await;
    let second = Arc::new(Mutex::new(None));
    let progress = {
        let (second, from, to) = (second.clone(), home.from(), home.to());
        move |what: &str| {
            if !what.starts_with("Copying attachments") {
                return;
            }
            let import = Import {
                from: from.clone(),
                to: to.clone(),
                replace: false,
            };
            // On a thread of its own: this one is in the first import.
            let other = std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let env = crate::home::env();
                runtime.block_on(talia_import::import(import, &env, Box::new(|_| {})))
            });
            *second.lock().unwrap() = Some(other.join().unwrap().map(|_| ()));
        }
    };
    home.import_hearing(Box::new(progress)).await.unwrap();
    let second = second.lock().unwrap().take().unwrap();
    assert!(matches!(second, Err(Error::Importing(_))), "{second:?}");
    assert!(home.to().join("userdata/statev2.sqlite").is_file());
    // The lock went with the import.
    home.import_with(true).await.unwrap();
}

/// Counted before anything is made. The file is larger than any disk, holds
/// nothing and cannot be read, so that an import which did not count would pass
/// it by and succeed.
#[tokio::test(flavor = "multi_thread")]
async fn an_import_that_does_not_fit_copies_nothing() {
    let home = Home::at(HEAD).await;
    if talia_store::can_share_blocks(&home.path("")) {
        // There it takes no room.
        return;
    }
    home.write("from/userdata/attachments/huge", "");
    let huge = home.state().join("attachments/huge");
    let file = std::fs::OpenOptions::new().write(true).open(&huge);
    file.unwrap().set_len(1 << 43).unwrap();
    std::fs::set_permissions(&huge, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(std::fs::File::open(&huge).is_err(), "not to be run as root");

    let error = home.import().await.unwrap_err();

    let Error::NoSpace(no_space) = &error else {
        panic!("{error}");
    };
    assert!(no_space.short[0].needed >= 1 << 43, "{no_space:?}");
    let said = error.to_string();
    for part in ["nothing was copied", "stay in use afterwards", "--to"] {
        assert!(said.contains(part), "{said}");
    }
    assert!(!home.to().exists(), "the folder it made is still there");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_killed_import_left_is_not_in_the_way() {
    let home = Home::at(HEAD).await;
    home.write(
        "to/userdata.importing-20261201T000000/statev2.sqlite",
        "half",
    );
    // The lock it held on the data it was making, and what a server that was
    // turned away then made.
    drop(OwnerLock::acquire(&StateDir::new(home.to().join("userdata"))).unwrap());
    for folder in ["caches", "worktrees", "userdata/logs/provider"] {
        std::fs::create_dir_all(home.to().join(folder)).unwrap();
    }
    let report = home.import().await.unwrap();
    assert_eq!(report.backup, None);
    let entries = std::fs::read_dir(home.to()).unwrap();
    let names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
    let mut names = names;
    names.sort();
    assert_eq!(names, ["caches", "userdata", "worktrees"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_written_into_userdata_during_an_import_is_kept() {
    let home = Home::at(HEAD).await;
    let token = home.to().join("userdata/secrets/token");
    let written = token.clone();
    // A theme may have this name: only at the top is it the lock's.
    let theme = home.to().join("userdata/themes/server-owner.json");
    let themed = theme.clone();
    let progress = Box::new(move |line: &str| {
        if line.starts_with("Copying attachments") {
            std::fs::create_dir_all(themed.parent().unwrap()).unwrap();
            std::fs::write(&themed, "{}").unwrap();
            std::fs::create_dir_all(written.parent().unwrap()).unwrap();
            std::fs::write(&written, "made up").unwrap();
        }
    });
    let report = home.import_hearing(progress).await.unwrap();
    let backup = report.backup.expect("a backup");
    assert_eq!(
        std::fs::read(backup.join("secrets/token")).unwrap(),
        b"made up"
    );
    assert!(!token.exists());
    assert!(backup.join("themes/server-owner.json").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_first_import_takes_its_lock_along() {
    let home = Home::at(HEAD).await;
    // Not a file: the import fails when the database is done already.
    home.write("from/userdata/settings.json/file", "");
    std::fs::create_dir(home.to()).unwrap();
    let error = home.import().await.unwrap_err();
    assert!(matches!(error, Error::File { .. }), "{error}");
    let left = std::fs::read_dir(home.to()).unwrap().count();
    assert_eq!(left, 0);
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
