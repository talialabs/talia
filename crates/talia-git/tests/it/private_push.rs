//! A branch that follows a private repository beside the public one, as a
//! private pull request of TanStack Source does, is never published to the
//! public remote.

use std::fs;
use std::path::Path;

use talia_git::{GitDriver, Invoke};

use crate::support::{driver, env};

const PUBLIC: &str = "https://source.tanstack.com/@acme/app.git";
const PRIVATE: &str = "https://source.tanstack.com/@acme/app.private.git";
const BRANCH: &str = "t3code/pr-8/feature/8";

async fn git(driver: &GitDriver, cwd: &Path, args: &[&str]) {
    let invoke = Invoke::new("test", cwd, args.iter().copied());
    driver.run(invoke).await.unwrap();
}

#[tokio::test]
async fn what_follows_a_private_repository_is_pushed_there() {
    // The branch, what it follows, that remote's address, the configuration
    // beside it, and where a push of it goes, with the ref it follows there and
    // without.
    let cases = [
        (BRANCH, "feature/8", PRIVATE, None, ["acme", "acme"]),
        ("feature/8", "feature/8", PRIVATE, None, ["acme", "acme"]),
        // The user has all pushed to the public one.
        (
            BRANCH,
            "feature/8",
            PRIVATE,
            Some(("remote.pushDefault", "origin")),
            ["acme", "acme"],
        ),
        (
            "feature/8",
            "feature/8",
            PRIVATE,
            Some(("remote.pushDefault", "origin")),
            ["acme", "acme"],
        ),
        // The user says it of this branch.
        (
            BRANCH,
            "feature/8",
            PRIVATE,
            Some(("branch.t3code/pr-8/feature/8.pushRemote", "origin")),
            ["origin", "origin"],
        ),
        // A fork that is not private, as upstream.
        (
            BRANCH,
            "feature/8",
            "https://source.tanstack.com/@octo/app.git",
            None,
            ["origin", "origin"],
        ),
        (
            BRANCH,
            "feature/8",
            "https://github.com/acme/app.private.git",
            None,
            ["origin", "origin"],
        ),
    ];
    for (branch, followed, url, config, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let driver = driver(env(dir.path()));
        git(&driver, &repo, &["init", "-q", "-b", "main"]).await;
        git(&driver, &repo, &["config", "user.name", "t"]).await;
        git(&driver, &repo, &["config", "user.email", "t@t"]).await;
        let commit = ["commit", "-q", "--allow-empty", "-m", "one"];
        git(&driver, &repo, &commit).await;
        git(&driver, &repo, &["remote", "add", "origin", PUBLIC]).await;
        git(&driver, &repo, &["remote", "add", "acme", url]).await;
        let head = format!("refs/remotes/acme/{followed}");
        git(&driver, &repo, &["update-ref", &head, "HEAD"]).await;
        let upstream = format!("acme/{followed}");
        let switch = ["switch", "-q", "--track", "-c", branch, &upstream];
        git(&driver, &repo, &switch).await;
        if let Some((key, value)) = config {
            git(&driver, &repo, &["config", key, value]).await;
        }
        for (has_upstream, remote) in [true, false].into_iter().zip(expected) {
            if !has_upstream {
                git(&driver, &repo, &["update-ref", "-d", &head]).await;
            }
            let target = driver.resolve_push_target(&repo, branch, has_upstream);
            let target = target.await.unwrap().unwrap();
            assert_eq!(
                target.remote_name, remote,
                "{branch} of {url}, {config:?}, upstream there: {has_upstream}"
            );
        }
    }
}

/// A repository beside whose public remote there is the private one, and in it
/// `name`, at a commit of its own.
async fn beside_a_private_one(home: &Path, name: &str) -> (GitDriver, std::path::PathBuf) {
    let repo = home.join("repo");
    fs::create_dir(&repo).unwrap();
    let driver = driver(env(home));
    for args in [
        &["init", "-q", "-b", "main"] as &[&str],
        &["config", "user.name", "t"],
        &["config", "user.email", "t@t"],
        &["commit", "-q", "--allow-empty", "-m", "one"],
        &["remote", "add", "origin", PUBLIC],
        &["remote", "add", "acme", PRIVATE],
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
        &["switch", "-q", "-c", "secret"],
        &["commit", "-q", "--allow-empty", "-m", "private"],
        &["update-ref", &format!("refs/remotes/acme/{name}"), "HEAD"],
        &["switch", "-q", "main"],
        &["branch", "-q", "-D", "secret"],
    ] {
        git(&driver, &repo, args).await;
    }
    (driver, repo)
}

/// The branch was pushed to the private repository, then its worktree and the branch were deleted, and with the
/// branch its settings. A message to the thread makes both again from what was
/// pushed, without an upstream.
#[tokio::test]
async fn a_private_branch_that_was_made_again_is_pushed_to_the_private_repository() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), BRANCH).await;
    let path = dir.path().join("tree");
    let path = path.to_string_lossy();
    let found = driver.recreated_worktree(&repo, BRANCH, &path);
    let request = found.await.unwrap().unwrap();
    assert_eq!(request.ref_name, format!("refs/remotes/acme/{BRANCH}"));
    let settings = talia_git::WorktreeSettings {
        default_directory: dir.path().join("trees"),
        ..Default::default()
    };
    let made = driver.create_worktree(&request, &settings, None).await;
    let made = made.unwrap();
    let cwd = Path::new(&made.path);
    let target = driver.resolve_push_target(cwd, BRANCH, false).await;
    assert_eq!(target.unwrap().unwrap().remote_name, "acme");
}

/// The same for a thread's new worktree that starts at the private branch.
#[tokio::test]
async fn a_worktree_from_a_private_branch_is_pushed_to_the_private_repository() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    let request = talia_git::NewWorktree {
        cwd: repo,
        ref_name: "acme/feature/8".to_owned(),
        new_ref_name: Some("t3code/ab12cd34".to_owned()),
        base_ref_name: Some("acme/feature/8".to_owned()),
        path: Some(dir.path().join("tree").to_string_lossy().into_owned()),
    };
    let settings = talia_git::WorktreeSettings::default();
    let made = driver.create_worktree(&request, &settings, None).await;
    let made = made.unwrap();
    let cwd = Path::new(&made.path);
    let target = driver.resolve_push_target(cwd, "t3code/ab12cd34", false);
    assert_eq!(target.await.unwrap().unwrap().remote_name, "acme");
}

/// The same from the local branch of a private pull request, as the picker of
/// a new thread's worktree and a handoff name it. Upstream publishes it too.
#[tokio::test]
async fn a_worktree_from_a_local_private_branch_is_not_pushed_to_the_public_remote() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    let track = ["branch", "-q", "--track", BRANCH, "acme/feature/8"];
    git(&driver, &repo, &track).await;
    let key = format!("branch.{BRANCH}.pushRemote");
    git(&driver, &repo, &["config", &key, "acme"]).await;
    let request = talia_git::NewWorktree {
        cwd: repo,
        ref_name: BRANCH.to_owned(),
        new_ref_name: Some("t3code/ab12cd34".to_owned()),
        base_ref_name: Some(BRANCH.to_owned()),
        path: Some(dir.path().join("tree").to_string_lossy().into_owned()),
    };
    let settings = talia_git::WorktreeSettings::default();
    let made = driver.create_worktree(&request, &settings, None).await;
    let made = made.unwrap();
    let cwd = Path::new(&made.path);
    let target = driver.resolve_push_target(cwd, "t3code/ab12cd34", false);
    let target = target.await.unwrap().map(|target| target.remote_name);
    assert_ne!(target.as_deref(), Some("origin"));
}

/// Any other branch is private as long as it holds a commit that only the
/// private repository has.
#[tokio::test]
async fn a_branch_is_private_while_it_holds_a_private_commit() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    let target = async |branch: &str, has_upstream: bool| {
        let target = driver.resolve_push_target(&repo, branch, has_upstream);
        target.await.unwrap().unwrap().remote_name
    };
    let commit = ["commit", "-q", "--allow-empty", "-m", "more"];
    git(&driver, &repo, &["branch", "-q", "from-public"]).await;
    let switch = ["switch", "-q", "--no-track", "-c", "by-hand"];
    git(&driver, &repo, &[&switch[..], &["acme/feature/8"]].concat()).await;
    git(&driver, &repo, &commit).await;
    // One that follows the public main as its base, and one a local branch.
    git(&driver, &repo, &["branch", "-q", "on-main"]).await;
    git(
        &driver,
        &repo,
        &["branch", "-q", "-u", "origin/main", "on-main"],
    )
    .await;
    git(
        &driver,
        &repo,
        &["branch", "-q", "--track", "on-local", "by-hand"],
    )
    .await;
    git(&driver, &repo, &["switch", "-q", "from-public"]).await;
    git(&driver, &repo, &commit).await;

    assert_eq!(target("by-hand", false).await, "acme");
    assert_eq!(target("on-main", true).await, "acme");
    assert_eq!(target("on-local", true).await, "acme");
    assert_eq!(target("from-public", false).await, "origin");

    // The pull request was merged, so its commits are public now.
    let merged = ["update-ref", "refs/remotes/origin/main", "acme/feature/8"];
    git(&driver, &repo, &merged).await;
    assert_eq!(target("by-hand", false).await, "origin");
    assert_eq!(target("on-main", true).await, "origin");
}
