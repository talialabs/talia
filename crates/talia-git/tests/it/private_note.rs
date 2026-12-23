//! The note `branch.<name>.talia-private` goes along when talia makes a branch
//! from a noted one.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use talia_git::{GitDriver, Invoke, NewWorktree, WorktreeSettings};

use crate::support::{driver, env};

const NOTE: &str = "acme/app.private";

async fn git(driver: &GitDriver, cwd: &Path, args: &[&str]) -> String {
    let invoke = Invoke::new("test", cwd, args.iter().copied()).allow_failure();
    let done = driver.run(invoke).await.unwrap();
    done.stdout.trim().to_owned()
}

/// A repository on `main`, with the branch `secret` noted as private and a ref
/// of a public remote.
async fn noted(home: &Path) -> (GitDriver, PathBuf) {
    let repo = home.join("repo");
    fs::create_dir(&repo).unwrap();
    let driver = driver(env(home));
    for args in [
        &["init", "-q", "-b", "main"] as &[&str],
        &["config", "user.name", "t"],
        &["config", "user.email", "t@t"],
        &["commit", "-q", "--allow-empty", "-m", "one"],
        &[
            "remote",
            "add",
            "origin",
            "https://example.com/acme/app.git",
        ],
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
        &["switch", "-q", "-c", "secret"],
        &["commit", "-q", "--allow-empty", "-m", "private"],
        &["switch", "-q", "main"],
        &["config", "branch.secret.talia-private", NOTE],
    ] {
        git(&driver, &repo, args).await;
    }
    (driver, repo)
}

async fn note_of(driver: &GitDriver, repo: &Path, branch: &str) -> String {
    let key = format!("branch.{branch}.talia-private");
    git(driver, repo, &["config", "--get", &key]).await
}

async fn worktree(
    driver: &GitDriver,
    repo: &Path,
    from: &str,
    branch: &str,
    path: &Path,
) -> PathBuf {
    let request = NewWorktree {
        cwd: repo.to_owned(),
        ref_name: from.to_owned(),
        new_ref_name: Some(branch.to_owned()),
        base_ref_name: Some(from.to_owned()),
        path: Some(path.to_string_lossy().into_owned()),
    };
    let settings = WorktreeSettings::default();
    let made = driver.create_worktree(&request, &settings, None).await;
    PathBuf::from(made.unwrap().path)
}

async fn create_ref(driver: &GitDriver, repo: &Path, name: &str) {
    let input = serde_json::from_value(json!({ "cwd": repo, "refName": name }));
    driver.create_ref(&input.unwrap()).await.unwrap();
}

#[tokio::test]
async fn a_new_branch_from_a_noted_one_is_noted() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = noted(dir.path()).await;
    driver
        .create_branch(&repo, "Made.of/v1.2", "secret")
        .await
        .unwrap();
    assert_eq!(note_of(&driver, &repo, "Made.of/v1.2").await, NOTE);
    driver
        .branch_at(&repo, "for-a-commit", "refs/heads/secret")
        .await
        .unwrap();
    assert_eq!(note_of(&driver, &repo, "for-a-commit").await, NOTE);
    let tree = dir.path().join("tree");
    let tree = worktree(&driver, &repo, "secret", "t3code/ab12cd34", &tree).await;
    assert_eq!(note_of(&driver, &tree, "t3code/ab12cd34").await, NOTE);
    // From what is checked out.
    create_ref(&driver, &tree, "from-head").await;
    assert_eq!(note_of(&driver, &repo, "from-head").await, NOTE);
    // And of a copy of a copy.
    driver
        .create_branch(&repo, "again", "from-head")
        .await
        .unwrap();
    assert_eq!(note_of(&driver, &repo, "again").await, NOTE);
    driver
        .rename_branch(&repo, "again", "renamed", true)
        .await
        .unwrap();
    assert_eq!(note_of(&driver, &repo, "renamed").await, NOTE);
    assert_eq!(note_of(&driver, &repo, "again").await, "");
}

#[tokio::test]
async fn a_worktree_that_is_made_again_from_a_noted_branch_is_noted() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = noted(dir.path()).await;
    git(&driver, &repo, &["switch", "-q", "secret"]).await;
    let path = dir.path().join("tree");
    let path = path.to_string_lossy();
    let found = driver.recreated_worktree(&repo, "gone", &path);
    let request = found.await.unwrap().unwrap();
    let settings = WorktreeSettings::default();
    let made = driver.create_worktree(&request, &settings, None).await;
    made.unwrap();
    assert_eq!(note_of(&driver, &repo, "gone").await, NOTE);
}

#[tokio::test]
async fn a_branch_from_a_public_ref_is_not_noted() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = noted(dir.path()).await;
    // A remote's branch of the noted one's name, which is not noted.
    let update = ["update-ref", "refs/remotes/origin/secret", "main"];
    git(&driver, &repo, &update).await;
    for (name, start) in [("a", "main"), ("b", "origin/main"), ("c", "origin/secret")] {
        driver.create_branch(&repo, name, start).await.unwrap();
    }
    create_ref(&driver, &repo, "d").await;
    let head = git(&driver, &repo, &["rev-parse", "secret"]).await;
    driver.branch_at(&repo, "e", &head).await.unwrap();
    for name in ["a", "b", "c", "d", "e"] {
        assert_eq!(note_of(&driver, &repo, name).await, "", "{name}");
    }
}

#[tokio::test]
async fn a_repository_without_a_note_gets_no_setting() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = noted(dir.path()).await;
    let unset = ["config", "--unset", "branch.secret.talia-private"];
    git(&driver, &repo, &unset).await;
    let config = repo.join(".git/config");
    let before = fs::read_to_string(&config).unwrap();
    driver.create_branch(&repo, "a", "secret").await.unwrap();
    create_ref(&driver, &repo, "b").await;
    driver
        .branch_at(&repo, "c", "refs/heads/main")
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
}

/// Git could publish a branch of private commits that lacks its note.
#[tokio::test]
async fn a_branch_whose_note_cannot_be_written_is_not_made() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = noted(dir.path()).await;
    fs::write(repo.join(".git/config.lock"), "").unwrap();
    let made = driver.branch_at(&repo, "copy", "refs/heads/secret").await;
    assert!(made.is_err());
    let made = driver.create_branch(&repo, "other", "secret").await;
    assert!(made.is_err());
    let format = "--format=%(refname:short)";
    let branches = git(&driver, &repo, &["for-each-ref", format, "refs/heads"]).await;
    assert_eq!(branches, "main\nsecret");
}

/// Names that are taken, while no setting can be written.
#[tokio::test]
async fn t165d_a_branch_that_was_there_is_never_removed_for_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = noted(dir.path()).await;
    for args in [
        &["switch", "-q", "-c", "mine", "main"] as &[&str],
        &["commit", "-q", "--allow-empty", "-m", "only here"],
        &["switch", "-q", "secret"],
    ] {
        git(&driver, &repo, args).await;
    }
    let list = ["for-each-ref", "refs/heads"];
    let before = git(&driver, &repo, &list).await;
    fs::write(repo.join(".git/config.lock"), "").unwrap();
    let start = "refs/heads/secret";
    assert!(driver.branch_at(&repo, "mine", start).await.is_err());
    assert!(driver.create_branch(&repo, "mine", "secret").await.is_err());
    let input = serde_json::from_value(json!({ "cwd": repo, "refName": "mine" }));
    assert!(driver.create_ref(&input.unwrap()).await.is_err());
    // A free name whose note fails: the worktree's folder goes too.
    let path = dir.path().join("tree");
    for name in ["mine", "free"] {
        let request = NewWorktree {
            cwd: repo.clone(),
            ref_name: "secret".to_owned(),
            new_ref_name: Some(name.to_owned()),
            base_ref_name: None,
            path: Some(path.to_string_lossy().into_owned()),
        };
        let settings = WorktreeSettings::default();
        let made = driver.create_worktree(&request, &settings, None).await;
        assert!(made.is_err(), "{name}");
        assert!(!path.exists(), "{name}");
    }
    assert_eq!(git(&driver, &repo, &list).await, before);
}
