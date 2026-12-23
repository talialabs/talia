//! A push that may only run approved hooks, when what it finds is not what was
//! approved, and hooks switched off against an environment that says otherwise.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use talia_git::{GitDriver, Invoke};

use crate::support::{driver, env};

/// A repository on `topic`, one commit ahead of `main`, and an empty bare
/// remote of it.
struct Pushing {
    dir: tempfile::TempDir,
    repo: PathBuf,
    remote: PathBuf,
}

async fn run(driver: &GitDriver, cwd: &Path, args: &[&str]) -> String {
    let invoke = Invoke::new("test", cwd, args.iter().copied()).allow_failure();
    driver.run(invoke).await.unwrap().stdout.trim().to_owned()
}

/// A hook that notes `label` in `ran` when it runs.
fn hook(folder: &Path, label: &str, ran: &Path) {
    fs::create_dir_all(folder).unwrap();
    let file = folder.join("pre-push");
    let script = format!("#!/bin/sh\necho {label} >> '{}'\n", ran.display());
    fs::write(&file, script).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
}

impl Pushing {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let remote = dir.path().join("remote.git");
        fs::create_dir(&repo).unwrap();
        let driver = driver(env(dir.path()));
        let bare = remote.to_str().unwrap();
        run(&driver, dir.path(), &["init", "-q", "--bare", bare]).await;
        run(&driver, &repo, &["init", "-q", "-b", "main"]).await;
        run(&driver, &repo, &["config", "user.name", "t"]).await;
        run(&driver, &repo, &["config", "user.email", "t@t"]).await;
        run(
            &driver,
            &repo,
            &["commit", "-q", "--allow-empty", "-m", "one"],
        )
        .await;
        run(&driver, &repo, &["switch", "-q", "-c", "topic"]).await;
        run(
            &driver,
            &repo,
            &["commit", "-q", "--allow-empty", "-m", "two"],
        )
        .await;
        run(&driver, &repo, &["remote", "add", "origin", bare]).await;
        Self { dir, repo, remote }
    }

    fn ran(&self) -> String {
        fs::read_to_string(self.dir.path().join("ran")).unwrap_or_default()
    }

    /// The remote's `topic`; empty while nothing was pushed.
    async fn pushed(&self) -> String {
        let driver = driver(env(self.dir.path()));
        // The server's git takes a bare repository only when it is named.
        let args = [
            "--git-dir=.",
            "rev-parse",
            "--quiet",
            "--verify",
            "refs/heads/topic",
        ];
        run(&driver, &self.remote, &args).await
    }
}

#[tokio::test]
async fn a_hook_edited_after_the_approval_stops_the_push() {
    let at = Pushing::new().await;
    let driver = driver(env(at.dir.path()));
    let hooks = at.repo.join(".git/hooks");
    let ran = at.dir.path().join("ran");
    let state = at.dir.path().join("state");
    hook(&hooks, "approved", &ran);
    let found = driver.push_hooks(&at.repo).await.unwrap().expect("a hook");

    for digest in [Some(found.digest.clone()), None] {
        let (limited, refused) = driver
            .pushing_approved(&at.repo, digest, state.clone())
            .await
            .unwrap();
        hook(&hooks, "edited", &ran);
        let failed = limited.push_current_branch(&at.repo, None, None).await;
        let failed = failed.expect_err("nothing is pushed").to_string();
        assert!(failed.contains("push hooks changed"), "{failed}");
        let left = refused.take().expect("the hooks as they are");
        assert_ne!(left.digest, found.digest);
        assert_eq!(at.pushed().await, "");
        assert_eq!(at.ran(), "");
    }

    let current = driver.push_hooks(&at.repo).await.unwrap().expect("a hook");
    let (limited, refused) = driver
        .pushing_approved(&at.repo, Some(current.digest), state)
        .await
        .unwrap();
    let pushed = limited.push_current_branch(&at.repo, None, None).await;
    pushed.unwrap();
    assert!(refused.take().is_none());
    assert_ne!(at.pushed().await, "");
    assert_eq!(at.ran(), "edited\n");
}

#[tokio::test]
async fn hooks_stay_off_against_what_the_environment_says() {
    let at = Pushing::new().await;
    let others = at.dir.path().join("others");
    hook(&others, "inherited", &at.dir.path().join("ran"));
    let mut environment = env(at.dir.path());
    // As a git that started the server leaves it: it wins over every other
    // configuration but the command line.
    let inherited = format!("'core.hooksPath={}'", others.display());
    environment.insert("GIT_CONFIG_PARAMETERS".into(), inherited.into());
    let on = driver(environment);

    let off = on.without_hooks();
    off.push_current_branch(&at.repo, None, None).await.unwrap();
    assert_ne!(at.pushed().await, "");
    assert_eq!(at.ran(), "");

    // And it does run when nothing switches hooks off.
    run(&on, &at.repo, &["push", "-q", "origin", "topic:other"]).await;
    assert_eq!(at.ran(), "inherited\n");
}
