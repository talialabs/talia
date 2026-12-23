//! What only shows while a worktree is being made: progress, and the cleanup
//! after a cancel.

use std::path::Path;
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use talia_git::{
    CountToo, Error, NewWorktree, RemoveWorktree, Unasked, WorktreeEvent, WorktreeProgress,
    WorktreeSettings,
};
use tokio_util::sync::CancellationToken;

use crate::support::{driver, env};

fn shell(env: &talia_git::Env, cwd: &Path, script: &str) -> String {
    let output = std::process::Command::new("sh")
        .args(["-c", &format!("set -e\n{script}")])
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .output()
        .unwrap();
    assert!(output.status.success(), "{script}");
    String::from_utf8(output.stdout).unwrap()
}

fn repository(root: &Path) -> talia_git::Env {
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let env = env(&root.join("home"));
    shell(
        &env,
        &root.join("repo"),
        "git -c init.defaultBranch=main init -q
         git config user.name Test && git config user.email test@example.com
         echo one > a.txt && git add -A && git commit -qm base",
    );
    env
}

fn request(root: &Path, branch: &str) -> NewWorktree {
    NewWorktree {
        cwd: root.join("repo"),
        ref_name: "main".into(),
        new_ref_name: Some(branch.into()),
        base_ref_name: Some("main".into()),
        path: None,
    }
}

fn settings(root: &Path) -> WorktreeSettings {
    WorktreeSettings {
        default_directory: root.join("worktrees"),
        home: root.join("home"),
        ..WorktreeSettings::default()
    }
}

#[tokio::test]
async fn reports_progress() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let env = repository(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let progress: WorktreeProgress = Arc::new({
        let seen = Arc::clone(&seen);
        move |event: WorktreeEvent<'_>| seen.lock().unwrap().push(format!("{event:?}"))
    });
    let made = driver(env)
        .create_worktree(&request(&root, "shown"), &settings(&root), Some(&progress))
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.first().unwrap(), "BranchCreated", "{seen:?}");
    assert!(
        seen.iter()
            .any(|e| e == "Checkout { percent: 100, completed: 1, total: 1 }"),
        "{seen:?}"
    );
    assert_eq!(seen.last().unwrap(), &format!("Claimed({:?})", made.path));
}

#[tokio::test]
async fn cancel_removes_what_was_half_made() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let env = repository(&root);
    let ready = root.join("ready");
    shell(
        &env,
        &root,
        &format!(
            "mkfifo '{}'
             printf '#!/bin/sh\\necho > \"{}\"\\nsleep 600\\n' > repo/.git/hooks/post-checkout
             chmod +x repo/.git/hooks/post-checkout",
            ready.display(),
            ready.display()
        ),
    );
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let git = driver(env.clone()).with_cancel(cancel.clone());
        let (request, settings) = (request(&root, "dropped"), settings(&root));
        async move { git.create_worktree(&request, &settings, None).await }
    });
    tokio::fs::read(&ready).await.unwrap();
    cancel.cancel();
    assert!(matches!(running.await.unwrap(), Err(Error::Cancelled)));

    let repo = root.join("repo");
    assert_eq!(shell(&env, &repo, "git branch --list dropped"), "");
    let listed = shell(&env, &repo, "git worktree list --porcelain");
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
    let left = std::fs::read_dir(root.join("worktrees/repo"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(left, 0);
}

/// Who removes what nobody asked for looks once more when git's checks are done.
#[tokio::test]
async fn a_last_look_keeps_the_folder() {
    let top = tempfile::tempdir().unwrap();
    let root = top.path().canonicalize().unwrap();
    let env = repository(&root);
    let git = driver(env);
    let (request, settings) = (request(&root, "mine"), settings(&root));
    let made = git.create_worktree(&request, &settings, None).await;
    let path = std::path::PathBuf::from(made.unwrap().path);
    let removal = RemoveWorktree {
        cwd: root.join("repo"),
        path: path.clone(),
        ..RemoveWorktree::default()
    };
    for (reason, stays) in [(Some("a program came"), true), (None, false)] {
        let last_look = |_| -> BoxFuture<'_, Option<String>> {
            Box::pin(async move { reason.map(str::to_owned) })
        };
        let unasked = Unasked {
            submodules: Some(CountToo {
                ignored: false,
                snapshots: true,
                main_keeps: false,
            }),
            last_look: &last_look,
        };
        let removed = git.remove_unasked(&removal, unasked).await;
        assert_eq!(removed.is_err(), stays, "{removed:?}");
        assert_eq!(path.join("a.txt").exists(), stays);
    }
}

/// No file of a new worktree is as new as its index, so git does not read each
/// of them again on every status. The last step is left to the background and
/// waits for the next second.
#[tokio::test]
async fn the_index_of_a_new_worktree_ends_up_newer_than_its_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let env = repository(&root);
    let git = driver(env.clone());
    // As an agent's move, whose call ends once its thread is in the worktree.
    let call = CancellationToken::new();
    let made = git
        .with_cancel(call.clone())
        .create_worktree(&request(&root, "fresh"), &settings(&root), None)
        .await
        .unwrap();
    call.cancel();
    let worktree = Path::new(&made.path);
    git.index_refreshed(worktree).await;

    let index = shell(&env, worktree, "git rev-parse --git-path index");
    let second = |path: &Path| {
        let modified = std::fs::metadata(path).unwrap().modified().unwrap();
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let index = Path::new(index.trim());
    assert!(second(index) > second(&worktree.join("a.txt")));
    assert!(!index.with_extension("talia-refresh").exists());
    assert!(!index.with_extension("lock").exists());
}

/// A cancel can land while `git branch` has made the branch and not yet ended:
/// the branch is this creation's to delete all the same.
#[tokio::test]
async fn a_cancel_while_git_makes_the_branch_still_removes_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let env = repository(&root);
    let (ready, released) = (root.join("ready"), root.join("released"));
    shell(
        &env,
        &root,
        &format!(
            "mkfifo '{ready}'
             cat > repo/.git/hooks/reference-transaction <<'HOOK'
#!/bin/sh
[ \"$1\" = committed ] && [ ! -e '{released}' ] && grep -q refs/heads/dropped || exit 0
echo > '{ready}'
until [ -e '{released}' ]; do sleep 0.02; done
HOOK
             chmod +x repo/.git/hooks/reference-transaction",
            ready = ready.display(),
            released = released.display()
        ),
    );
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let git = driver(env.clone()).with_cancel(cancel.clone());
        let (request, settings) = (request(&root, "dropped"), settings(&root));
        async move { git.create_worktree(&request, &settings, None).await }
    });
    tokio::fs::read(&ready).await.unwrap();
    cancel.cancel();
    // The creation hears of the cancel before the hook lets git end.
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    std::fs::write(&released, "").unwrap();
    assert!(matches!(running.await.unwrap(), Err(Error::Cancelled)));

    let repo = root.join("repo");
    assert_eq!(shell(&env, &repo, "git branch --list dropped"), "");
}
