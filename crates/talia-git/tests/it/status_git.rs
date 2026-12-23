//! What a status read gives git and what it leaves behind, seen through a
//! stand-in that passes on to the real git.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_git::{GitDriver, GitSettings, LocalStatusOptions};

use crate::support::{Counter, driver, env};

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
    assert!(arguments.contains("/hooks --git-dir "), "{arguments}");
    let seen = std::fs::read_to_string(seen).unwrap();
    for hook in ["loud", "far"] {
        let key = format!("hook.{hook}.enabled");
        assert_eq!(given(&seen, &key).as_deref(), Some("false"), "{key}");
    }
}

/// A worktree beside its bare repository, which Git does not find from its own
/// folder (`safe.bareRepository=explicit`): the fetch runs there.
#[tokio::test]
async fn the_background_fetch_of_a_bare_repository_is_given_none_of_its_hooks() {
    let repository = Repository::new();
    repository.shell(
        "git clone -q --bare ../origin.git ../proj/.bare
         cd ../proj/.bare
         git config remote.origin.fetch '+refs/heads/*:refs/remotes/origin/*'
         git config hook.loud.command true
         git config hook.loud.event reference-transaction
         git fetch -q origin
         git worktree add -q ../main main
         cd ../main && git branch -q --set-upstream-to=origin/main",
    );
    let seen = repository.root.join("seen");
    let git = repository.driver(&format!(
        "case \" $* \" in *' fetch '*) env > '{}';; esac",
        seen.display()
    ));

    git.status_details(
        &repository.root.join("proj/main"),
        LocalStatusOptions::default(),
    )
    .await
    .unwrap();

    let seen = std::fs::read_to_string(seen).unwrap();
    assert_eq!(given(&seen, "hook.loud.enabled").as_deref(), Some("false"));
}

fn copies(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder.join(".git"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".talia-refresh-"))
        .collect()
}

/// A pipe that a script writes to when it runs, and what ends once it did.
fn signal(repository: &Repository) -> (PathBuf, tokio::sync::oneshot::Receiver<()>) {
    let started = repository.root.join("started");
    repository.shell(&format!("mkfifo '{}'", started.display()));
    let (running, runs) = tokio::sync::oneshot::channel();
    let pipe = started.clone();
    // A thread of its own: nothing waits for it if the script never runs.
    std::thread::spawn(move || {
        let _ = std::fs::read(pipe);
        running.send(())
    });
    (started, runs)
}

/// A driver whose refresh of the index copy says that it runs and does not end.
fn stuck_in_the_refresh(repository: &Repository, started: &Path) -> GitDriver {
    repository.driver(&format!(
        "case \" $* \" in *' update-index '*) : > '{}'; exec sleep 30;; esac",
        started.display()
    ))
}

/// A client that goes away, or a poll that is stopped, drops the read half way.
#[tokio::test]
async fn a_read_given_up_leaves_no_copy_of_the_index() {
    let repository = Repository::new();
    let (started, runs) = signal(&repository);
    let git = stuck_in_the_refresh(&repository, &started);

    tokio::select! {
        read = git.status_details_local(&repository.folder, LocalStatusOptions::default()) => {
            panic!("the read ended: {read:?}");
        }
        _ = runs => {}
    }

    assert_eq!(copies(&repository.folder), Vec::<String>::new());
}

/// The real git holds `<copy>.lock` while a filter reads a file, and killed
/// before it can act on SIGTERM it leaves it. The filter stops it first, so
/// that this does not depend on which of the two signals it sees.
#[tokio::test]
async fn a_read_given_up_leaves_no_lock_of_the_copy() {
    let repository = Repository::new();
    let (started, runs) = signal(&repository);
    repository.shell(&format!(
        "git config filter.slow.clean \"kill -STOP \\$PPID; : > '{}'; exec sleep 30\"
         echo '*.txt filter=slow' > .git/info/attributes
         touch -d 2001-01-01T00:00:00Z a.txt",
        started.display()
    ));
    let git = driver(env(&repository.root.join("home")));
    let mut read =
        Box::pin(git.status_details_local(&repository.folder, LocalStatusOptions::default()));

    tokio::select! {
        read = &mut read => panic!("the read ended: {read:?}"),
        _ = runs => {}
    }
    let held = copies(&repository.folder);
    assert!(held.iter().any(|name| name.ends_with(".lock")), "{held:?}");
    drop(read);

    assert_eq!(copies(&repository.folder), Vec::<String>::new());
}

/// Several features have a driver of their own, and may read one repository at
/// the same time.
#[tokio::test]
async fn a_read_leaves_the_index_copy_of_another_driver_alone() {
    let repository = Repository::new();
    let (started, runs) = signal(&repository);
    let first = stuck_in_the_refresh(&repository, &started);
    let mut held =
        Box::pin(first.status_details_local(&repository.folder, LocalStatusOptions::default()));
    tokio::select! {
        read = &mut held => panic!("the read ended: {read:?}"),
        _ = runs => {}
    }
    let copy = copies(&repository.folder);
    assert_eq!(copy.len(), 1, "{copy:?}");

    driver(env(&repository.root.join("home")))
        .status_details_local(&repository.folder, LocalStatusOptions::default())
        .await
        .unwrap();

    assert_eq!(copies(&repository.folder), copy);
}

/// The names in the repository's object folders that a fetch can leave.
fn downloads(repository: &Repository) -> Vec<String> {
    let objects = repository.folder.join(".git/objects");
    let mut names = Vec::new();
    for folder in [objects.clone(), objects.join("pack")] {
        for entry in std::fs::read_dir(folder).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if name.starts_with("tmp_") {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

/// A fetch that is cut off leaves what it had half downloaded only in a folder
/// of its own, which goes. A half download that was there before is another
/// git's and stays.
#[tokio::test]
async fn a_fetch_that_is_cut_off_leaves_nothing_half_downloaded() {
    let repository = Repository::new();
    std::fs::write(
        repository.folder.join(".git/objects/pack/tmp_pack_theirs"),
        "half",
    )
    .unwrap();
    // What a killed `index-pack` leaves, written where git would write it.
    let git = repository.driver(
        "case \" $* \" in *' fetch '*) \
         d=${GIT_OBJECT_DIRECTORY:-.git/objects}; mkdir -p \"$d/pack\"; \
         echo half > \"$d/pack/tmp_pack_ours\"; exit 1;; esac",
    );

    git.status_details(&repository.folder, LocalStatusOptions::default())
        .await
        .unwrap();

    assert_eq!(downloads(&repository), ["tmp_pack_theirs"]);
}

/// What another pushed is there after the fetch, in the repository itself.
#[tokio::test]
async fn the_objects_of_a_background_fetch_are_taken_over() {
    // With and without the hook that takes them over: git before 2.28 has none.
    for version in [
        "",
        "case \" $* \" in *' version '*) echo 'git version 2.27.0'; exit;; esac",
    ] {
        for unpack in ["1", "100"] {
            let repository = Repository::new();
            repository.shell(&format!(
                "git config fetch.unpackLimit {unpack}
                 git clone -q ../origin.git ../other -b main
                 cd ../other
                 echo two > b.txt && git add -A
                 git -c user.name=T -c user.email=t@example.com commit -qm two
                 git push -q"
            ));

            repository
                .driver(version)
                .status_details(&repository.folder, LocalStatusOptions::default())
                .await
                .unwrap();

            // Read by a git that knows of no other object folder.
            repository.shell(
                "test \"$(git log -1 --format=%s origin/main)\" = two
                 git cat-file -p origin/main:b.txt
                 git fsck --connectivity-only",
            );
            assert_eq!(
                downloads(&repository),
                Vec::<String>::new(),
                "{version} {unpack}"
            );
        }
    }
}
