//! What others do in a folder while an undo puts its files back.

use super::restarts::{steps, stored_until};
use super::worktree::{git, make_repository};
use super::*;

const OTHER: &str = "thread-other";

/// A thread in the worktree `tree`.
fn thread_in(tree: &Path, thread: &str) -> Value {
    json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": format!("command-{thread}"), "threadId": thread, "projectId": PROJECT,
        "title": thread,
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": "feature", "worktreePath": tree.display().to_string(),
    })
}

fn message_to(thread: &str, name: &str, text: &str) -> Value {
    json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": format!("command-{name}"), "threadId": thread,
        "messageId": format!("message-{name}"), "text": text, "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    })
}

async fn there_is(what: &str, path: &Steps<'_>, look: impl Fn() -> bool) {
    let wait = async {
        while !look() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let found = tokio::time::timeout(LONGEST_WAIT, wait).await;
    assert!(found.is_ok(), "no {what}:\n{}", path.trouble());
}

/// The undo first makes the agent forget, which can take long. A thread that
/// comes to the folder meanwhile was not there when the undo looked for others.
#[tokio::test]
async fn an_undo_does_not_take_what_another_thread_writes_meanwhile() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let tree = home.path().join("tree");
    let folder = tree.display().to_string();
    git(
        &home.project(),
        &["worktree", "add", "-q", "-b", "feature", &folder],
    );
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project().await;
    path.dispatch(thread_in(&tree, THREAD)).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let mut checkpoints = Vec::new();
    for (name, text) in [("first", "write first.txt"), ("second", "write second.txt")] {
        let run = path.send(name, text).await;
        assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
        checkpoints.push(watch.captured(&mut path.client, &run).await);
    }

    let config = home.path().join("home/.claude");
    std::fs::write(config.join("linger"), "").expect("a file");
    path.dispatch(json!({
        "type": "checkpoint.rollback", "commandId": "command-undo", "threadId": THREAD,
        "scopeId": checkpoints[0]["scopeId"], "checkpointId": checkpoints[0]["id"],
        "restoreFiles": true,
    }))
    .await;
    let lingers = || config.join("lingers").exists();
    there_is("agent that forgets", &path, lingers).await;

    path.dispatch(thread_in(&tree, OTHER)).await;
    path.dispatch(message_to(OTHER, "other", "write mine.txt"))
        .await;
    let log = server.log.clone();
    let waits = || {
        log.text()
            .contains("a turn waits for an undo in its folder")
    };
    there_is("turn of the other thread", &path, || {
        waits() || tree.join("mine.txt").exists()
    })
    .await;
    std::fs::remove_file(config.join("linger")).expect("the file");

    let over = |stored: &Stored| {
        let done = |wanted: &str| {
            let mut effects = stored.effects.iter();
            effects.any(|(kind, status, _)| kind == wanted && status == "succeeded")
        };
        done("provider-thread.rollback") && !tree.join("second.txt").exists()
    };
    stored_until(&mut path, &mut watch, "end of the undo", over).await;
    let other = path.run_of("other");
    let ended = |stored: &Stored| {
        stored
            .run(&other)
            .last()
            .is_some_and(|it| it == "completed")
    };
    stored_until(&mut path, &mut watch, "end of the other turn", ended).await;
    assert!(tree.join("first.txt").exists());
    assert!(tree.join("mine.txt").exists(), "{}", path.trouble());
    assert!(waits(), "{}", path.trouble());
    drop(path);
    server.stop().await;
}

pub(super) fn undo_to(checkpoint: &Value, name: &str) -> Value {
    json!({
        "type": "checkpoint.rollback", "commandId": format!("command-{name}"),
        "threadId": THREAD, "scopeId": checkpoint["scopeId"], "checkpointId": checkpoint["id"],
        "restoreFiles": true,
    })
}

/// Three turns of a thread in a new worktree, each of which writes a file, and
/// the checkpoint after each.
pub(super) async fn three_turns<'a>(path: &mut Steps<'a>) -> (Watch<'a>, Vec<Value>) {
    let new = json!({"type": "worktree", "baseRef": "main"});
    let mut run = path.launch_in("first", "write first.txt", new).await;
    let mut watch = Watch::open(path.home, &mut path.client).await;
    let mut checkpoints = Vec::new();
    for next in ["second", "third", ""] {
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
        checkpoints.push(watch.captured(&mut path.client, &run).await);
        if !next.is_empty() {
            run = path.send(next, &format!("write {next}.txt")).await;
        }
    }
    (watch, checkpoints)
}

/// The newest worktree of the repository, and its branch.
fn newest_worktree(repository: &Path) -> (PathBuf, String) {
    let made = git(repository, &["worktree", "list", "--porcelain"]);
    let last = |name| made.lines().rev().find_map(|it| it.strip_prefix(name));
    let folder = last("worktree ").expect("a worktree");
    let branch = last("branch refs/heads/").expect("a branch");
    (folder.into(), branch.to_owned())
}

/// That `count` undos are over.
fn undone(count: usize) -> impl Fn(&Stored) -> bool {
    move |stored: &Stored| {
        let effects = stored.effects.iter();
        let done = effects.filter(|(kind, status, _)| {
            kind == "provider-thread.rollback" && status == "succeeded"
        });
        done.count() == count
    }
}

/// First the whole folder is gone, then a removal left files but no checkout.
#[tokio::test]
async fn an_undo_makes_the_worktree_of_its_thread_again() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    std::fs::write(home.project().join(".git/info/exclude"), ".env\n").expect("a file");
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project().await;
    let (mut watch, checkpoints) = three_turns(&mut path).await;
    let (tree, _) = newest_worktree(&home.project());
    assert!(tree.join("third.txt").is_file(), "{}", tree.display());

    std::fs::remove_dir_all(&tree).expect("the worktree");
    path.dispatch(undo_to(&checkpoints[1], "undo-gone")).await;
    stored_until(&mut path, &mut watch, "end of the undo", undone(1)).await;
    assert!(tree.join(".git").is_file(), "{}", path.trouble());
    assert!(tree.join("first.txt").exists() && tree.join("second.txt").exists());
    assert!(!tree.join("third.txt").exists());

    std::fs::remove_file(tree.join(".git")).expect("the checkout");
    std::fs::write(tree.join(".env"), "mine").expect("a file");
    std::fs::write(tree.join("late.txt"), "late").expect("a file");
    path.dispatch(undo_to(&checkpoints[0], "undo-leftover"))
        .await;
    stored_until(&mut path, &mut watch, "end of the undo", undone(2)).await;
    assert!(tree.join(".git").is_file(), "{}", path.trouble());
    assert!(tree.join("first.txt").exists());
    assert!(!tree.join("second.txt").exists() && !tree.join("late.txt").exists());
    let env = std::fs::read_to_string(tree.join(".env"));
    assert_eq!(env.expect("the ignored file"), "mine");
    let beside = std::fs::read_dir(tree.parent().expect("a folder")).expect("a folder");
    assert_eq!(beside.count(), 1, "something is still set aside");
    drop(path);
    server.stop().await;
}

/// The same in a task folder, which holds a checkout of each of the project's
/// repositories: first all of it is gone, then the thread's own checkout, then
/// one beside it, when a package manager also put its own clone in a third place.
#[tokio::test]
async fn an_undo_makes_the_folder_of_a_task_again() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let library = home.path().join("lib");
    let dependency = home.project().join("dep");
    let commit = "-c user.name=Test -c user.email=test@localhost commit -qm One --allow-empty";
    for repository in [&library, &dependency] {
        std::fs::create_dir(repository).expect("a folder");
        git(repository, &["init", "-q", "-b", "main"]);
        git(repository, &commit.split(' ').collect::<Vec<_>>());
    }
    std::fs::write(home.project().join(".git/info/exclude"), "dep/\n").expect("a file");
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project().await;
    let tracked = path.client.call::<ProjectsMutateRpc>(json!({
        "type": "project.update", "commandId": "command-tracked", "projectId": PROJECT,
        "trackedFolders": [{"path": library.display().to_string(), "name": "lib"}],
    }));
    assert!(tracked.await.is_some(), "{}", path.trouble());
    let (mut watch, checkpoints) = three_turns(&mut path).await;
    let (tree, branch) = newest_worktree(&home.project());
    let (beside, same) = newest_worktree(&library);
    assert_eq!(beside.parent(), tree.parent(), "one folder for the task");
    assert_eq!(branch, same);
    let nested = tree.join("dep");
    assert!(nested.join(".git").is_file(), "{}", tree.display());
    assert!(tree.join("third.txt").is_file(), "{}", tree.display());

    std::fs::remove_dir_all(tree.parent().expect("a folder")).expect("the task's folder");
    path.dispatch(undo_to(&checkpoints[1], "undo-gone")).await;
    stored_until(&mut path, &mut watch, "end of the undo", undone(1)).await;
    for checkout in [&tree, &beside] {
        assert!(checkout.join(".git").is_file(), "{}", path.trouble());
        assert_eq!(git(checkout, &["branch", "--show-current"]), branch);
    }
    assert!(tree.join("first.txt").exists() && tree.join("second.txt").exists());
    assert!(!tree.join("third.txt").exists());

    std::fs::write(beside.join("mine.txt"), "mine").expect("a file");
    std::fs::remove_dir_all(&tree).expect("the thread's own checkout");
    path.dispatch(undo_to(&checkpoints[0], "undo-own")).await;
    stored_until(&mut path, &mut watch, "end of the undo", undone(2)).await;
    assert_eq!(git(&tree, &["branch", "--show-current"]), branch);
    assert!(tree.join("first.txt").exists(), "{}", path.trouble());
    assert!(!tree.join("second.txt").exists());
    let mine = std::fs::read_to_string(beside.join("mine.txt"));
    assert_eq!(mine.expect("the file beside"), "mine");

    let run = path.send("fourth", "write fourth.txt").await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
    watch.captured(&mut path.client, &run).await;
    assert!(tree.join("fourth.txt").exists());
    let ignored = json!({"ignoreRepositories": ["dep"]}).to_string();
    std::fs::write(home.project().join("t3.json"), ignored).expect("a file");
    std::fs::remove_dir_all(&nested).expect("the dependency");
    std::fs::create_dir(&nested).expect("a folder");
    git(&nested, &["init", "-q"]);
    std::fs::write(nested.join("installed.txt"), "installed").expect("a file");
    std::fs::remove_dir_all(&beside).expect("the checkout beside");
    path.dispatch(undo_to(&checkpoints[0], "undo-beside")).await;
    stored_until(&mut path, &mut watch, "end of the undo", undone(3)).await;
    assert_eq!(git(&beside, &["branch", "--show-current"]), branch);
    assert!(tree.join("first.txt").exists(), "{}", path.trouble());
    assert!(!tree.join("fourth.txt").exists());
    let installed = std::fs::read_to_string(nested.join("installed.txt"));
    assert_eq!(installed.expect("the clone's file"), "installed");
    drop(path);
    server.stop().await;
}
