//! When a checkpoint that was made ready is used. The commands are those of
//! upstream's `checkpoint capture reads the repository with one rev-parse`
//! (`GitVcsDriver.test.ts`); what the snapshots hold is compared in
//! `upstream.rs` (`prepared_draft`).

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use talia_git::{Capture, CommitOptions, GitDriver, Stage, checkpoint_ref};

use crate::support::{driver, env};
use crate::upstream::sh;

/// A repository, and a driver whose git notes what it is asked.
struct World {
    temp: tempfile::TempDir,
    git: GitDriver,
    repo: PathBuf,
}

impl World {
    fn new(setup: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for folder in ["home", "repo", "bin"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        let mut env = env(&root.join("home"));
        let repo = root.join("repo");
        let init =
            "set -e\ngit init -q\ngit config user.name t\ngit config user.email t@example.com";
        sh(&env, &repo, &format!("{init}\n{setup}"));
        let real = sh(&env, &repo, "command -v git");
        let note = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            root.join("commands").display(),
            real.trim()
        );
        let script = root.join("bin/git");
        fs::write(&script, note).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let path = env[std::ffi::OsStr::new("PATH")].to_string_lossy();
        let path = format!("{}:{path}", root.join("bin").display());
        env.insert("PATH".into(), path.into());
        Self {
            temp,
            git: driver(env),
            repo,
        }
    }

    /// Whether git was asked to `read-tree` since the last time this was asked.
    fn read_a_tree(&self) -> bool {
        let log = self.temp.path().join("commands");
        let commands = fs::read_to_string(&log).unwrap_or_default();
        fs::write(&log, "").unwrap();
        commands
            .lines()
            .any(|line| line.split(' ').any(|word| word == "read-tree"))
    }

    /// What git was asked since the last time this was asked, without options.
    fn asked(&self) -> Vec<String> {
        let log = self.temp.path().join("commands");
        let commands = fs::read_to_string(&log).unwrap_or_default();
        fs::write(&log, "").unwrap();
        commands.lines().map(str::to_owned).collect()
    }

    async fn prepare(&self, cwd: &Path) -> bool {
        self.read_a_tree();
        self.git.prepare_checkpoint(cwd).await;
        self.read_a_tree()
    }

    async fn capture(&self, ordinal: u64) -> bool {
        let capture = Capture {
            cwd: self.repo.clone(),
            checkpoint_ref: checkpoint_ref("scope", ordinal),
            ..Capture::default()
        };
        self.git.capture_checkpoint(&capture).await.unwrap();
        self.read_a_tree()
    }
}

const BASE: &str = "mkdir dir && echo one > dir/a && git add -A && git commit -qm base";

#[tokio::test]
async fn a_prepared_index_saves_the_capture_its_read_tree() {
    let world = World::new(BASE);
    assert!(world.capture(1).await, "nothing was made ready");
    assert!(world.prepare(&world.repo).await);
    fs::write(world.repo.join("new"), "during the draft\n").unwrap();
    assert!(!world.capture(2).await);
    let left = fs::read_dir(world.repo.join(".git")).unwrap();
    let left: Vec<_> = left
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("t3-"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

/// What is made ready holds no file: a capture that takes it still reads the
/// work tree, also an edit that keeps a file's size and time.
#[tokio::test]
async fn files_changed_after_preparing_are_captured() {
    let world = World::new(&format!(
        "{BASE}\n\
         git config core.trustctime false\n\
         touch -d 2023-11-14T22:13:20Z dir/a && git update-index --refresh -q\n\
         touch -d 2023-11-14T22:13:20Z .git/index"
    ));
    assert!(world.prepare(&world.repo).await);
    let env = env(&world.temp.path().join("home"));
    sh(
        &env,
        &world.repo,
        "printf 'two\\n' > dir/a && touch -d 2023-11-14T22:13:20Z dir/a && echo typed > new",
    );
    assert!(!world.capture(1).await, "the prepared index was not used");
    let snapshot = format!("git show {0}:dir/a {0}:new", checkpoint_ref("scope", 1));
    assert_eq!(sh(&env, &world.repo, &snapshot), "two\ntyped\n");
}

#[tokio::test]
async fn a_prepared_index_is_not_used_once_the_index_changed() {
    let world = World::new(BASE);
    assert!(world.prepare(&world.repo).await);
    let env = env(&world.temp.path().join("home"));
    sh(&env, &world.repo, "echo two > dir/b && git add dir/b");
    assert!(world.capture(1).await);
}

#[tokio::test]
async fn nothing_is_prepared_where_git_could_run_a_hook_or_for_a_folder_inside() {
    let world = World::new(BASE);
    assert!(!world.prepare(&world.repo.join("dir")).await);
    let env = env(&world.temp.path().join("home"));
    sh(
        &env,
        &world.repo,
        "git config hook.example.event post-index-change\n\
         git config hook.example.command true",
    );
    assert!(!world.prepare(&world.repo).await);
    assert!(world.capture(1).await);
}

#[tokio::test]
async fn preparing_runs_no_hook_of_the_repository() {
    let world = World::new(&format!(
        "{BASE}\n\
         printf '#!/bin/sh\\ntouch \"$HOME/ran\"\\n' > .git/hooks/post-index-change\n\
         chmod +x .git/hooks/post-index-change"
    ));
    let ran = world.temp.path().join("home/ran");
    let _ = fs::remove_file(&ran);
    assert!(world.prepare(&world.repo).await);
    assert!(!ran.exists());
}

/// Only a moved thread has files that are as Git stores them. Everywhere else a
/// commit asks for the list of them, once for each staging, and does the rest
/// as upstream does.
#[tokio::test]
async fn a_commit_without_files_of_a_move_asks_one_thing_more() {
    let world = World::new(BASE);
    let chosen = ["new".to_owned()];
    for files in [None, Some(&chosen[..])] {
        fs::write(world.repo.join("new"), format!("{files:?}\n")).unwrap();
        world.asked();
        let stage = Some(Stage {
            files,
            unverified: false,
        });
        let options = CommitOptions {
            stage,
            ..CommitOptions::default()
        };
        let made = world.git.commit(&world.repo, "New", "", options).await;
        made.unwrap().unwrap();
        let asked = world.asked();
        let count = |what: &str| asked.iter().filter(|it| it.contains(what)).count();
        let list = "rev-parse --show-toplevel --absolute-git-dir";
        assert_eq!(count(list), 1, "{asked:#?}");
        for of_a_move in ["hash-object", "check-attr", "ls-files -t", "--refresh"] {
            assert_eq!(count(of_a_move), 0, "{asked:#?}");
        }
        assert_eq!(count("add -A"), 1, "{asked:#?}");
        let whole = asked.iter().any(|it| it.ends_with("add -A"));
        assert_eq!(whole, files.is_none(), "{asked:#?}");
    }
}
