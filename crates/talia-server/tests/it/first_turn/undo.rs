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
