//! What a status read gives git and what it leaves behind, seen through a
//! stand-in that passes on to the real git.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_git::{GitDriver, GitSettings, LocalStatusOptions};

use crate::support::{Counter, env};

struct Repository {
    _temp: tempfile::TempDir,
    root: PathBuf,
    folder: PathBuf,
}

impl Repository {
    /// One commit on `main`, which tracks a bare repository beside it.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let folder = root.join("repo");
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let repository = Self {
            _temp: temp,
            root,
            folder,
        };
        repository.shell(
            "git init -q --bare ../origin.git
             git -c init.defaultBranch=main init -q
             git config user.name Test && git config user.email test@example.com
             echo one > a.txt && git add -A && git commit -qm base
             git remote add origin ../origin.git && git push -qu origin main",
        );
        repository
    }

    fn shell(&self, script: &str) {
        let status = std::process::Command::new("sh")
            .args(["-c", &format!("set -e\n{script}")])
            .current_dir(&self.folder)
            .env_clear()
            .envs(env(&self.root.join("home")))
            .status()
            .unwrap();
        assert!(status.success(), "{script}");
    }

    /// A driver whose git runs `first` and then the real one.
    fn driver(&self, first: &str) -> GitDriver {
        let program = self.root.join("stand-in-git");
        std::fs::write(&program, format!("#!/bin/sh\n{first}\nexec git \"$@\"\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut settings = GitSettings::new(env(&self.root.join("home")));
        settings.program = program;
        GitDriver::new(settings, Arc::new(Counter::default()))
    }
}

/// The value the environment gives git for `key`, as `GIT_CONFIG_*` pairs.
fn given(environment: &str, key: &str) -> Option<String> {
    let value = |name: &str| {
        let line = environment.lines().find_map(|line| {
            let (found, value) = line.split_once('=')?;
            (found == name).then_some(value)
        });
        line.map(str::to_owned)
    };
    let count: usize = value("GIT_CONFIG_COUNT")?.parse().ok()?;
    let at =
        (0..count).rfind(|at| value(&format!("GIT_CONFIG_KEY_{at}")).as_deref() == Some(key))?;
    value(&format!("GIT_CONFIG_VALUE_{at}"))
}

/// Git before 2.54 knows no hooks in its configuration, so what the fetch is
/// given is what is checked.
#[tokio::test]
async fn the_background_fetch_is_given_no_hook_of_either_kind() {
    let repository = Repository::new();
    repository.shell(
        "git config hook.loud.command true && git config hook.loud.event reference-transaction
         git config --global hook.far.command true
         git config --global hook.far.event reference-transaction",
    );
    let seen = repository.root.join("seen");
    let arguments = repository.root.join("arguments");
    let git = repository.driver(&format!(
        "case \" $* \" in *' fetch '*) env > '{}'; echo \"$*\" > '{}';; esac",
        seen.display(),
        arguments.display()
    ));

    git.status_details(&repository.folder, LocalStatusOptions::default())
        .await
        .unwrap();

    let arguments = std::fs::read_to_string(arguments).unwrap();
    assert!(
        arguments.contains("-c core.hooksPath=/dev/null "),
        "{arguments}"
    );
    let seen = std::fs::read_to_string(seen).unwrap();
    for hook in ["loud", "far"] {
        let key = format!("hook.{hook}.enabled");
        assert_eq!(given(&seen, &key).as_deref(), Some("false"), "{key}");
    }
}

fn copies(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder.join(".git"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".talia-refresh-"))
        .collect()
}

/// A client that goes away, or a poll that is stopped, drops the read half way.
#[tokio::test]
async fn a_read_given_up_leaves_no_copy_of_the_index() {
    let repository = Repository::new();
    let started = repository.root.join("started");
    repository.shell(&format!("mkfifo '{}'", started.display()));
    // The refresh of the copy says that it runs and does not end.
    let git = repository.driver(&format!(
        "case \" $* \" in *' update-index '*) : > '{}'; exec sleep 30;; esac",
        started.display()
    ));
    let (running, runs) = tokio::sync::oneshot::channel();
    // A thread of its own: nothing waits for it if the refresh never starts.
    std::thread::spawn(move || running.send(std::fs::read(started)));

    tokio::select! {
        read = git.status_details_local(&repository.folder, LocalStatusOptions::default()) => {
            panic!("the read ended: {read:?}");
        }
        _ = runs => {}
    }

    assert_eq!(copies(&repository.folder), Vec::<String>::new());
}
