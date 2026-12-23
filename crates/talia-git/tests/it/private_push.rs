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
    let refused = push_of(&driver, cwd, "t3code/ab12cd34", false).await;
    assert_eq!(
        refused.unwrap_err(),
        "\"t3code/ab12cd34\" holds commits of the private repository acme/app.private, so \
         nothing was pushed to origin. To push it to the private repository, run \
         `git config branch.t3code/ab12cd34.pushRemote acme`. If its commits may be seen at \
         origin, run `git config branch.t3code/ab12cd34.pushRemote origin`."
    );
    // Either is then done.
    for remote in ["acme", "origin"] {
        let set = ["config", "branch.t3code/ab12cd34.pushRemote", remote];
        git(&driver, cwd, &set).await;
        let pushed = push_of(&driver, cwd, "t3code/ab12cd34", false).await;
        assert_eq!(pushed.as_deref(), Ok(remote));
    }
}

/// The remote that a push of `branch` goes to, or why it is refused.
async fn push_of(
    driver: &GitDriver,
    cwd: &Path,
    branch: &str,
    has_upstream: bool,
) -> Result<String, String> {
    let target = driver.resolve_push_target(cwd, branch, has_upstream);
    let target = target.await.unwrap().unwrap().remote_name;
    let source = format!("refs/heads/{branch}");
    let looked = driver.refuse_private_commits(cwd, &source, Some(branch), Some(&target));
    match looked.await {
        Ok(()) => Ok(target),
        Err(talia_git::Error::Git(error)) => Err(error.detail.clone()),
        Err(error) => panic!("{error}"),
    }
}

async fn all(driver: &GitDriver, repo: &Path, commands: &[&[&str]]) {
    for args in commands {
        git(driver, repo, args).await;
    }
}

const COMMIT: &[&str] = &["commit", "-q", "--allow-empty", "-m", "more"];

/// Any branch is refused as long as it holds a commit that only the private
/// repository has, whatever it follows.
#[tokio::test]
async fn a_branch_is_refused_while_it_holds_a_private_commit() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    let by_hand = &[
        "switch",
        "-q",
        "--no-track",
        "-c",
        "by-hand",
        "acme/feature/8",
    ];
    let held = &["update-ref", "refs/remotes/origin/same", "origin/main"];
    all(
        &driver,
        &repo,
        &[
            &["branch", "-q", "from-public"],
            by_hand,
            COMMIT,
            // One that follows the public main as its base, one a local branch,
            // and one its own name at the public remote.
            &["branch", "-q", "on-main"],
            &["branch", "-q", "-u", "origin/main", "on-main"],
            &["branch", "-q", "--track", "on-local", "by-hand"],
            &["branch", "-q", "same"],
            held,
            &["branch", "-q", "-u", "origin/same", "same"],
            &["switch", "-q", "from-public"],
            COMMIT,
        ],
    )
    .await;
    let branches = [
        ("by-hand", false),
        ("on-main", true),
        ("on-local", true),
        ("same", true),
    ];
    for (branch, has_upstream) in branches {
        let pushed = push_of(&driver, &repo, branch, has_upstream).await;
        assert!(pushed.is_err(), "{branch}: {pushed:?}");
    }
    let pushed = push_of(&driver, &repo, "from-public", false).await;
    assert_eq!(pushed.as_deref(), Ok("origin"));

    // The pull request was merged, so its commits are public now.
    let merged = ["update-ref", "refs/remotes/origin/main", "acme/feature/8"];
    git(&driver, &repo, &merged).await;
    for (branch, has_upstream) in branches {
        let pushed = push_of(&driver, &repo, branch, has_upstream).await;
        assert_eq!(pushed.as_deref(), Ok("origin"), "{branch}");
    }
}

/// `origin` is the user's fork and behind; the newest public commits are at
/// the public repository, and the private pull request was made on top of them.
#[tokio::test]
async fn a_public_branch_ahead_of_the_users_fork_is_pushed() {
    // Of a repository nobody named public, it cannot be told.
    let elsewhere = "https://example.invalid/app";
    for (upstream, pushed) in [(PUBLIC, true), (elsewhere, false)] {
        let dir = tempfile::tempdir().unwrap();
        let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
        all(
            &driver,
            &repo,
            &[
                &["remote", "set-url", "origin", "https://example.invalid/me"],
                &["remote", "add", "upstream", upstream],
                &["commit", "-q", "--allow-empty", "-m", "public, newer"],
                &["update-ref", "refs/remotes/upstream/main", "HEAD"],
                &["commit", "-q", "--allow-empty", "-m", "private, on it"],
                &["update-ref", "refs/remotes/acme/feature/8", "HEAD"],
                &["branch", "-q", "--no-track", "mine", "upstream/main"],
            ],
        )
        .await;
        let went = push_of(&driver, &repo, "mine", false).await;
        assert_eq!(went.is_ok(), pushed, "{upstream}: {went:?}");
    }
}

/// All is pushed to a fork that was added and never fetched: nothing says what
/// it holds, and every public commit is also in the private repository.
#[tokio::test]
async fn a_public_branch_goes_to_a_fork_that_was_never_fetched() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    all(
        &driver,
        &repo,
        &[
            &["remote", "add", "fork", "https://example.invalid/fork"],
            &["config", "remote.pushDefault", "fork"],
            &["branch", "-q", "--no-track", "mine", "origin/main"],
        ],
    )
    .await;
    let pushed = push_of(&driver, &repo, "mine", false).await;
    assert_eq!(pushed.as_deref(), Ok("fork"));
}

/// Each history below leaves a private commit that no ref of the private
/// repository has, or none that says so, and a branch that holds it.
#[tokio::test]
async fn a_private_commit_is_known_without_a_ref_of_its_repository() {
    let own = format!("branch.{BRANCH}.pushRemote");
    let (track, private): (&[&str], &[&str]) = (
        &["switch", "-q", "--track", "-c", BRANCH, "acme/feature/8"],
        &["config", &own, "acme"],
    );
    let amend: &[&str] = &["commit", "-q", "--amend", "--allow-empty", "-m", "new"];
    let mine: &[&str] = &["branch", "-q", "--no-track", "mine", BRANCH];
    let forget: &[&str] = &["update-ref", "-d", "refs/remotes/acme/feature/8"];
    let elsewhere = "refs/remotes/origin/main";
    let cases: [(&str, &[&[&str]]); 6] = [
        ("amended, not pushed", &[track, private, amend, mine]),
        ("never fetched", &[track, private, forget, mine]),
        (
            "amended after the branch was made",
            &[track, private, COMMIT, mine, amend],
        ),
        (
            "pushed again by force, and fetched",
            &[
                &["branch", "-q", "--no-track", "mine", "acme/feature/8"],
                &["update-ref", "refs/remotes/acme/feature/8", elsewhere],
            ],
        ),
        (
            "the remote was renamed",
            &[track, private, mine, &["remote", "rename", "acme", "other"]],
        ),
        (
            "the remote was renamed by hand",
            &[
                &["branch", "-q", "--no-track", "mine", "acme/feature/8"],
                &["config", "--rename-section", "remote.acme", "remote.other"],
            ],
        ),
    ];
    for (what, commands) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
        all(&driver, &repo, commands).await;
        let pushed = push_of(&driver, &repo, "mine", false).await;
        assert!(pushed.is_err(), "{what}: {pushed:?}");
    }
}

/// git lets a remote's name be the beginning of another's: `--remotes=acme` is
/// then also what `acme/private` has.
#[tokio::test]
async fn a_private_remote_named_below_the_public_one_stays_private() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    all(
        &driver,
        &repo,
        &[
            &["branch", "-q", "--no-track", "mine", "acme/feature/8"],
            &["remote", "remove", "acme"],
            &["remote", "rename", "origin", "acme"],
            // A newer git refuses to add such a name, but reads it.
            &["config", "remote.acme/private.url", PRIVATE],
            &["update-ref", "refs/remotes/acme/private/feature/8", "mine"],
        ],
    )
    .await;
    assert!(push_of(&driver, &repo, "mine", false).await.is_err());
}

/// What counts is where git writes, not the remote's name.
#[tokio::test]
async fn a_private_remote_that_is_pushed_elsewhere_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    let track = ["branch", "-q", "--track", BRANCH, "acme/feature/8"];
    git(&driver, &repo, &track).await;
    let pushed = push_of(&driver, &repo, BRANCH, true).await;
    assert_eq!(pushed.as_deref(), Ok("acme"));
    let set = ["remote", "set-url", "--push", "acme", PUBLIC];
    git(&driver, &repo, &set).await;
    assert!(push_of(&driver, &repo, BRANCH, true).await.is_err());
}

/// The whole push: a public remote that is a folder gets nothing, and gets the
/// public branch.
#[tokio::test]
async fn a_refused_push_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    let public = public_at(dir.path(), &driver, &repo).await;
    let private = ["switch", "-q", "--no-track", "-c", "mine", "acme/feature/8"];
    git(&driver, &repo, &private).await;
    assert!(driver.push_current_branch(&repo, None, None).await.is_err());
    let asked = driver.push_current_branch_to(&repo, "origin").await;
    assert!(asked.is_err());
    assert_eq!(heads(&public), Vec::<String>::new());

    all(&driver, &repo, &[&["switch", "-q", "main"], COMMIT]).await;
    driver.push_current_branch(&repo, None, None).await.unwrap();
    assert_eq!(heads(&public), ["main"]);
}

/// A repository that never had a private remote is pushed as before: nothing
/// but its list of remotes is looked at, so neither refs of a remote that is
/// gone nor a host that does not answer keep a push back.
#[tokio::test]
async fn a_repository_without_a_private_remote_is_pushed_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = beside_a_private_one(dir.path(), "feature/8").await;
    let public = public_at(dir.path(), &driver, &repo).await;
    all(
        &driver,
        &repo,
        &[
            &[
                "remote",
                "set-url",
                "acme",
                "https://example.invalid/acme/app",
            ],
            // Of no remote, with a commit that no other ref has.
            &["update-ref", "refs/remotes/gone/x", "acme/feature/8"],
            &["switch", "-q", "--no-track", "-c", "mine", "acme/feature/8"],
            COMMIT,
        ],
    )
    .await;
    let pushed = driver.push_current_branch(&repo, None, None).await.unwrap();
    assert_eq!(pushed.upstream_branch.as_deref(), Some("origin/mine"));
    assert_eq!(heads(&public), ["mine"]);
    // Nothing more is looked at: a ref that git cannot read keeps nothing back.
    let broken = repo.join(".git/refs/remotes/gone/broken");
    fs::write(broken, format!("{}\n", "1".repeat(40))).unwrap();
    git(&driver, &repo, COMMIT).await;
    driver.push_current_branch(&repo, None, None).await.unwrap();

    // One that nobody can reach: the push says so itself.
    let set = ["remote", "set-url", "origin", "/nowhere/app.git"];
    git(&driver, &repo, &set).await;
    git(&driver, &repo, COMMIT).await;
    let pushed = push_of(&driver, &repo, "mine", true).await;
    assert_eq!(pushed.as_deref(), Ok("origin"));
}

/// Makes `origin` an empty repository in a folder.
async fn public_at(home: &Path, driver: &GitDriver, repo: &Path) -> std::path::PathBuf {
    let public = home.join("public.git");
    let folder = public.to_string_lossy();
    all(
        driver,
        repo,
        &[
            &["init", "-q", "--bare", &folder],
            &["remote", "set-url", "origin", &folder],
        ],
    )
    .await;
    public
}

/// The branches of a bare repository, read from its files.
fn heads(repository: &Path) -> Vec<String> {
    let names = fs::read_dir(repository.join("refs/heads")).unwrap();
    let names = names.map(|name| name.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<String> = names.collect();
    names.sort();
    names
}

// ---- T165: findings of read/private-push-3. Each of these fails. ----

/// A commit of the private pull request with something in it.
async fn with_a_private_file(home: &Path) -> (GitDriver, std::path::PathBuf) {
    let (driver, repo) = beside_a_private_one(home, "old").await;
    all(&driver, &repo, &[&["switch", "-q", "--detach", "main"]]).await;
    fs::write(repo.join("secret.txt"), "secret\n").unwrap();
    all(
        &driver,
        &repo,
        &[
            &["add", "."],
            &["commit", "-q", "-m", "private file"],
            &["update-ref", "refs/remotes/acme/feature/8", "HEAD"],
            &["switch", "-q", "main"],
            // The public main went on.
            &["commit", "-q", "--allow-empty", "-m", "public, newer"],
            &["update-ref", "refs/remotes/origin/main", "main"],
        ],
    )
    .await;
    (driver, repo)
}

/// What `commands` leave on `mine` has the private file, and is sent nowhere
/// public.
async fn stays_private(commands: &[&[&str]]) {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    all(&driver, &repo, commands).await;
    git(&driver, &repo, &["cat-file", "-e", "mine:secret.txt"]).await;
    let pushed = push_of(&driver, &repo, "mine", false).await;
    assert!(pushed.is_err(), "goes to {pushed:?}");
}

const MINE: &[&str] = &["switch", "-q", "--no-track", "-c", "mine", "acme/feature/8"];

#[tokio::test]
async fn t165_a_private_commit_amended_on_a_new_branch() {
    stays_private(&[MINE, &["commit", "-q", "--amend", "-m", "again"]]).await;
}

#[tokio::test]
async fn t165_private_commits_rebased_on_a_new_branch() {
    stays_private(&[MINE, &["rebase", "-q", "origin/main"]]).await;
}

#[tokio::test]
async fn t165_a_private_commit_cherry_picked() {
    let new = &["switch", "-q", "--no-track", "-c", "mine", "origin/main"];
    stays_private(&[new, &["cherry-pick", "acme/feature/8"]]).await;
}

#[tokio::test]
async fn t165_private_commits_squashed() {
    let new = &["switch", "-q", "--no-track", "-c", "mine", "origin/main"];
    let squash = &["merge", "-q", "--squash", "acme/feature/8"];
    stays_private(&[new, squash, &["commit", "-q", "-m", "squashed"]]).await;
}

/// `git fetch --prune` after the private pull request was closed.
#[tokio::test]
async fn t165_the_private_ref_was_pruned() {
    let prune = &["update-ref", "-d", "refs/remotes/acme/feature/8"];
    stays_private(&[MINE, prune]).await;
}

/// The branch of the private pull request itself is still there.
#[tokio::test]
async fn t165_the_private_remote_was_removed() {
    stays_private(&[
        &["switch", "-q", "--track", "-c", "mine", "acme/feature/8"],
        &["config", "branch.mine.pushRemote", "acme"],
        &[
            "config",
            "branch.mine.t3-pull-request",
            "https://source.tanstack.com/@acme/app/pull/8",
        ],
        &["remote", "remove", "acme"],
    ])
    .await;
}

/// The private remote fetches into refs of its own choice.
#[tokio::test]
async fn t165_private_refs_outside_refs_remotes() {
    stays_private(&[
        MINE,
        &["update-ref", "refs/private/feature/8", "mine"],
        &["update-ref", "-d", "refs/remotes/acme/feature/8"],
        &[
            "config",
            "remote.acme.fetch",
            "+refs/heads/*:refs/private/*",
        ],
    ])
    .await;
}

/// The same, below the public remote's name.
#[tokio::test]
async fn t165_private_refs_below_the_public_name() {
    stays_private(&[
        MINE,
        &["update-ref", "refs/remotes/origin/private/feature/8", "mine"],
        &["update-ref", "-d", "refs/remotes/acme/feature/8"],
        &[
            "config",
            "remote.acme.fetch",
            "+refs/heads/*:refs/remotes/origin/private/*",
        ],
    ])
    .await;
}

/// `origin` was the private repository and is now the public one; its refs are
/// still those of before.
#[tokio::test]
async fn t165_origin_was_the_private_one() {
    stays_private(&[
        MINE,
        &["remote", "remove", "origin"],
        &["remote", "rename", "acme", "origin"],
        &["remote", "set-url", "origin", PUBLIC],
        &["remote", "add", "acme", PRIVATE],
    ])
    .await;
}

/// The private remote is written in the configuration of another worktree.
#[tokio::test]
async fn t165_the_private_remote_is_another_worktrees() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    let tree = dir.path().join("tree");
    let folder = tree.to_string_lossy();
    all(
        &driver,
        &repo,
        &[
            &["branch", "-q", "--no-track", "mine", "acme/feature/8"],
            &["config", "extensions.worktreeConfig", "true"],
            &["config", "--remove-section", "remote.acme"],
            &["worktree", "add", "-q", &folder, "mine"],
            // Git copies what is there to a new worktree, not what comes later.
            &["config", "--worktree", "remote.acme.url", PRIVATE],
        ],
    )
    .await;
    let pushed = push_of(&driver, &tree, "mine", false).await;
    assert!(pushed.is_err(), "goes to {pushed:?}");
}

/// An address that git or ssh spell out: an alias of `~/.ssh/config`, and one
/// of `insteadOf` in a branch's own `remote`.
#[tokio::test]
async fn t165_a_private_remote_under_an_ssh_alias() {
    let alias = "git@tanstack:acme/app.private.git";
    stays_private(&[MINE, &["remote", "set-url", "acme", alias]]).await;
}

/// A handoff's branch: this repository has the private remote but never
/// fetched it, and the commits came in a bundle.
#[tokio::test]
async fn t165_brought_by_a_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    let there = dir.path().join("there");
    let bundle = dir.path().join("move.bundle");
    let (folder, bundle) = (there.to_string_lossy(), bundle.to_string_lossy());
    all(
        &driver,
        &repo,
        &[
            &["switch", "-q", "--track", "-c", "mine", "acme/feature/8"],
            &["update-ref", "refs/t3/handoff/x", "mine"],
            &["bundle", "create", "-q", &bundle, "refs/t3/handoff/x"],
            &["init", "-q", "-b", "main", &folder],
        ],
    )
    .await;
    all(
        &driver,
        &there,
        &[
            &["remote", "add", "origin", PUBLIC],
            &["remote", "add", "acme", PRIVATE],
            &["fetch", "-q", &bundle, "+refs/t3/handoff/x:refs/t3/handoff/x"],
            &["update-ref", "refs/remotes/origin/main", "refs/t3/handoff/x~1"],
            &["update-ref", "refs/heads/mine", "refs/t3/handoff/x"],
            &["update-ref", "-d", "refs/t3/handoff/x"],
        ],
    )
    .await;
    let pushed = push_of(&driver, &there, "mine", false).await;
    assert!(pushed.is_err(), "goes to {pushed:?}");
}

/// talia writes `pushRemote` for a private pull request, and an existing remote
/// of the private repository may be pushed to a public address. Also what the
/// refusal tells a person to run "to push it to the private repository" ends
/// there.
#[tokio::test]
async fn t165_the_told_command_does_not_publish() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    let set = &["remote", "set-url", "--push", "acme", PUBLIC];
    all(&driver, &repo, &[MINE, set]).await;
    let refused = push_of(&driver, &repo, "mine", false).await.unwrap_err();
    let told = "To push it to the private repository, run \
                `git config branch.mine.pushRemote acme`";
    if refused.contains(told) {
        let run = ["config", "branch.mine.pushRemote", "acme"];
        git(&driver, &repo, &run).await;
    }
    let pushed = push_of(&driver, &repo, "mine", false).await;
    assert!(pushed.is_err(), "acme is written at {PUBLIC}: {pushed:?}");
}

/// The commands in the refusal do what they say for every name git takes, and
/// nothing else.
#[tokio::test]
async fn t165_the_told_commands_work() {
    for branch in ["fix(ui)/x", "it's", "a;touch${IFS}ran", "a&b", "$(touch${IFS}ran)"] {
        let dir = tempfile::tempdir().unwrap();
        let (driver, repo) = with_a_private_file(dir.path()).await;
        let new = ["branch", "-q", "--no-track", branch, "acme/feature/8"];
        git(&driver, &repo, &new).await;
        let refused = push_of(&driver, &repo, branch, false).await.unwrap_err();
        let command = refused.split('`').nth(1).unwrap();
        let ran = std::process::Command::new("sh")
            .args(["-c", command])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(!repo.join("ran").exists(), "{command} ran the branch's name");
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{command}: {said}");
        let pushed = push_of(&driver, &repo, branch, false).await;
        assert_eq!(pushed.as_deref(), Ok("acme"), "{command}");
    }
}

/// `git` for one test: `script` runs first, with the arguments.
fn wrapped(home: &Path, script: &str) -> GitDriver {
    use std::os::unix::fs::PermissionsExt;
    let real = std::env::var("PATH").unwrap();
    let real = real.split(':').map(|dir| Path::new(dir).join("git"));
    let mut real = real;
    let real = real.find(|git| git.exists()).unwrap();
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    let real = real.display();
    let text = format!("#!/bin/sh\nreal='{real}'\n{script}\nexec \"$real\" \"$@\"\n");
    fs::write(bin.join("git"), text).unwrap();
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(bin.join("git"), mode).unwrap();
    let mut env = env(home);
    let path = std::env::var("PATH").unwrap();
    env.insert("PATH".into(), format!("{}:{path}", bin.display()).into());
    driver(env)
}

/// Another git moves the branch between the look and the push: what was looked
/// at is what goes.
#[tokio::test]
async fn t165_the_branch_moves_after_the_look() {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    let public = public_at(dir.path(), &driver, &repo).await;
    all(&driver, &repo, &[COMMIT]).await;
    // An agent in the same checkout merges the private branch just then.
    let script = "case \" $* \" in *' push -- '*) \
                  \"$real\" merge -q -m merged acme/feature/8 >&2;; esac";
    let driver = wrapped(dir.path(), script);
    let _ = driver.push_current_branch(&repo, None, None).await;
    let has = std::process::Command::new("git")
        .args(["cat-file", "-e", "main:secret.txt"])
        .current_dir(&public)
        .output()
        .unwrap();
    assert!(!has.status.success(), "the private file is public");
}

/// A look that git did not finish is no look.
#[tokio::test]
async fn t165_the_commit_could_not_be_read() {
    let fails = "case \" $* \" in *' rev-parse --verify --quiet '*) exit 128;; esac";
    refuses_when(fails).await;
}

/// The same for the branches' settings: then no local branch is known to go to
/// the private repository.
#[tokio::test]
async fn t165_the_settings_could_not_be_read() {
    refuses_when("case \" $* \" in *' --get-regexp '*) exit 128;; esac").await;
}

async fn refuses_when(script: &str) {
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    all(
        &driver,
        &repo,
        &[
            &["branch", "-q", "--track", "theirs", "acme/feature/8"],
            &["branch", "-q", "--no-track", "mine", "acme/feature/8"],
            &["update-ref", "-d", "refs/remotes/acme/feature/8"],
        ],
    )
    .await;
    assert!(push_of(&driver, &repo, "mine", false).await.is_err());
    let driver = wrapped(dir.path(), script);
    let pushed = push_of(&driver, &repo, "mine", false).await;
    assert!(pushed.is_err(), "goes to {pushed:?}");
}

// ---- T165: what was found right. ----

/// Ordinary branches are pushed, and private ones refused, however the
/// repository keeps its refs.
#[tokio::test]
async fn t165_every_way_to_keep_refs() {
    let expire: &[&str] = &["reflog", "expire", "--expire=now", "--all"];
    let cases: [(&str, &[&[&str]]); 3] = [
        ("packed", &[&["pack-refs", "--all"]]),
        ("no reflog", &[expire]),
        ("collected", &[expire, &["gc", "-q", "--prune=now"]]),
    ];
    for (what, commands) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (driver, repo) = with_a_private_file(dir.path()).await;
        all(
            &driver,
            &repo,
            &[
                &["branch", "-q", "--track", "theirs", "acme/feature/8"],
                &["branch", "-q", "--no-track", "mine", "acme/feature/8"],
                &["switch", "-q", "--no-track", "-c", "public", "origin/main"],
                COMMIT,
            ],
        )
        .await;
        all(&driver, &repo, commands).await;
        let pushed = push_of(&driver, &repo, "public", false).await;
        assert_eq!(pushed.as_deref(), Ok("origin"), "{what}");
        let pushed = push_of(&driver, &repo, "mine", false).await;
        assert!(pushed.is_err(), "{what}: {pushed:?}");
    }
    // Without any log from the beginning.
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    fs::remove_dir_all(repo.join(".git/logs")).unwrap();
    let new = ["branch", "-q", "--no-track", "public", "origin/main"];
    git(&driver, &repo, &new).await;
    let pushed = push_of(&driver, &repo, "public", false).await;
    assert_eq!(pushed.as_deref(), Ok("origin"));
}

/// Shallow and partial clones of the public repository.
#[tokio::test]
async fn t165_shallow_and_partial_clones() {
    for option in ["--depth=1", "--filter=blob:none", "--filter=tree:0"] {
        let dir = tempfile::tempdir().unwrap();
        let (driver, repo) = with_a_private_file(dir.path()).await;
        let clone = dir.path().join("clone");
        let from = format!("file://{}", repo.display());
        let folder = clone.to_string_lossy();
        let allow = ["config", "uploadpack.allowFilter", "true"];
        git(&driver, &repo, &allow).await;
        let made = ["clone", "-q", option, "-b", "main", &from, &folder];
        git(&driver, &repo, &made).await;
        let heads = "+refs/remotes/acme/*:refs/remotes/acme/*";
        all(
            &driver,
            &clone,
            &[
                &["config", "user.name", "t"],
                &["config", "user.email", "t@t"],
                &["fetch", "-q", "origin", heads],
                &["remote", "add", "acme", PRIVATE],
                &["remote", "set-url", "origin", "https://nowhere.invalid/app"],
                &["switch", "-q", "--no-track", "-c", "public", "origin/main"],
                COMMIT,
                &["branch", "-q", "--no-track", "mine", "acme/feature/8"],
            ],
        )
        .await;
        let pushed = push_of(&driver, &clone, "public", false).await;
        assert_eq!(pushed.as_deref(), Ok("origin"), "{option}");
        let pushed = push_of(&driver, &clone, "mine", false).await;
        assert!(pushed.is_err(), "{option}: {pushed:?}");
    }
}

/// More that is refused: a merge of the private branch, a detached checkout, a
/// second private repository, private remotes under other addresses.
#[tokio::test]
async fn t165_more_that_is_refused() {
    let new: &[&str] = &["switch", "-q", "--no-track", "-c", "mine", "origin/main"];
    let merge: &[&str] = &["merge", "-q", "-m", "m", "acme/feature/8"];
    stays_private(&[new, merge]).await;
    for url in [
        "ssh://git@source.tanstack.com:22/acme/app.private",
        "git@Source.TanStack.com:/@Acme/App.private.git/",
    ] {
        stays_private(&[MINE, &["remote", "set-url", "acme", url]]).await;
    }
    let short = &["remote", "set-url", "acme", "ts:acme/app.private"];
    let long = "url.https://source.tanstack.com/@.insteadOf";
    stays_private(&[MINE, &["config", long, "ts:"], short]).await;

    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    let second = "https://source.tanstack.com/@acme/other.private.git";
    let add = &["remote", "add", "other", second];
    let to = &["config", "remote.pushDefault", "other"];
    all(&driver, &repo, &[MINE, add, to]).await;
    let pushed = push_of(&driver, &repo, "mine", false).await;
    assert!(pushed.is_err(), "{pushed:?}");
    let head = driver.refuse_private_commits(&repo, "HEAD", None, Some("origin"));
    assert!(head.await.is_err());
}

/// How long the look takes in a large repository.
#[tokio::test]
#[ignore = "a measurement"]
async fn t165_large() {
    use std::fmt::Write;
    let dir = tempfile::tempdir().unwrap();
    let (driver, repo) = with_a_private_file(dir.path()).await;
    let mut text = String::new();
    for at in 0..300_000 {
        let _ = write!(text, "commit refs/heads/big\ncommitter t <t@t> {at} +0000\ndata 1\nx\n");
    }
    for at in 0..5_000 {
        let _ = write!(text, "reset refs/remotes/origin/b{at}\nfrom refs/heads/big~{at}\n\n");
    }
    fs::write(dir.path().join("in"), text).unwrap();
    let ran = std::process::Command::new("git")
        .args(["fast-import", "--quiet"])
        .stdin(fs::File::open(dir.path().join("in")).unwrap())
        .current_dir(&repo)
        .status();
    assert!(ran.unwrap().success());
    all(
        &driver,
        &repo,
        &[
            &["remote", "add", "fork", "https://example.invalid/fork"],
            &["branch", "-q", "--track", "theirs", "acme/feature/8"],
            &["update-ref", "refs/remotes/acme/main", "big"],
        ],
    )
    .await;
    for target in ["origin", "fork"] {
        let at = std::time::Instant::now();
        let done = driver
            .refuse_private_commits(&repo, "refs/heads/big", Some("big"), Some(target))
            .await;
        println!("{target}: {:?}, {}", at.elapsed(), done.is_ok());
    }
}
