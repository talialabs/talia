//! Forks: a thread that goes on from a finished turn of another one.

use super::accounts::{config_folder, handoffs, has, told, use_two_accounts};
use super::*;

const FORK: &str = "thread-fork";
const SECOND: &str = "thread-fork-of-fork";

/// A project that is a repository, so that turns have checkpoints.
fn repository(home: &Home) {
    std::fs::write(home.project().join("a.txt"), "one\n").expect("a file");
    git(home, &["init", "-q", "-b", "main"]);
    git(home, &["add", "-A"]);
    git(home, &["commit", "-qm", "base"]);
}

/// The one conversation that ends with this message.
fn conversation(home: &Home, account: &str, last: &str) -> Vec<String> {
    let end = format!("The {last} message");
    let all = told(home, account);
    let mut found = all
        .iter()
        .filter(|prompts| prompts.last().is_some_and(|prompt| prompt.contains(&end)));
    match (found.next(), found.next()) {
        (Some(one), None) => one.clone(),
        _ => panic!("not one conversation ends with {last}: {all:?}"),
    }
}

/// Exactly these messages and nothing else, in this order.
fn said(home: &Home, account: &str, names: &[&str]) {
    let last = names.last().expect("a message");
    let prompts = conversation(home, account, last);
    assert_eq!(prompts.len(), names.len(), "{prompts:?}");
    for (prompt, name) in prompts.iter().zip(names) {
        has(prompt, &[&format!("The {name} message")], &["handoff"]);
    }
}

impl Steps<'_> {
    async fn fork(&mut self, source: &str, target: &str, point: Value) {
        self.dispatch(json!({
            "type": "thread.fork", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-{target}"),
            "sourceThreadId": source, "targetThreadId": target, "sourcePoint": point,
        }))
        .await;
    }

    /// Sends a message, waits for the end of its turn and returns its run.
    async fn turn(&mut self, thread: &str, name: &str, instance: Option<&str>) -> String {
        let run = self.say(thread, name, instance, "start_immediately").await;
        let mut watch = Watch::open_thread(self.home, &mut self.client, thread).await;
        let end = watch.ended(&mut self.client, &run).await;
        assert_eq!(end, "completed", "{}", self.trouble());
        run
    }
}

/// Stops the server and returns what went wrong.
async fn stop(home: &Home, server: Server) -> Vec<String> {
    let log = server.log.clone();
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    Stored::read(home).problems(&log.text())
}

#[tokio::test]
async fn a_fork_knows_what_came_before_it_and_both_threads_go_on() {
    let home = Home::new();
    use_two_accounts(&home);
    repository(&home);
    let latest = json!({"type": "latest_stable"});

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    path.create_on(THREAD, "claude_work").await;
    let first = path.turn(THREAD, "first", None).await;
    path.turn(THREAD, "second", None).await;
    let point = json!({"type": "run", "runId": first});
    path.fork(THREAD, FORK, point).await;
    path.turn(FORK, "third", None).await;
    path.turn(THREAD, "fourth", None).await;
    path.turn(FORK, "fifth", None).await;
    said(&home, "work", &["first", "third", "fifth"]);
    said(&home, "work", &["first", "second", "fourth"]);
    // Forked before the restart, first used after it.
    path.fork(FORK, SECOND, latest).await;
    drop(path);
    let problems = stop(&home, server).await;
    assert_eq!(problems, Vec::<String>::new());

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.turn(SECOND, "sixth", None).await;
    path.turn(FORK, "seventh", None).await;
    path.turn(THREAD, "eighth", None).await;
    said(&home, "work", &["first", "third", "fifth", "sixth"]);
    said(&home, "work", &["first", "third", "fifth", "seventh"]);
    said(&home, "work", &["first", "second", "fourth", "eighth"]);
    assert_eq!(told(&home, "work").len(), 3);
    assert_eq!(handoffs(&home), Vec::<Value>::new());
    drop(path);
    let problems = stop(&home, server).await;
    assert_eq!(problems, Vec::<String>::new());
}

/// A thread of two finished turns on the account `work`, and the first's run.
async fn two_turns(path: &mut Steps<'_>) -> Value {
    path.create_project().await;
    path.create_on(THREAD, "claude_work").await;
    let first = path.turn(THREAD, "first", None).await;
    path.turn(THREAD, "second", None).await;
    json!({"type": "run", "runId": first})
}

#[tokio::test]
async fn a_fork_on_another_account_is_told_what_came_before() {
    let home = Home::new();
    use_two_accounts(&home);
    repository(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let point = two_turns(&mut path).await;
    path.fork(THREAD, FORK, point).await;
    path.turn(FORK, "third", Some("claude_home")).await;
    path.turn(FORK, "fourth", None).await;
    path.turn(THREAD, "fifth", None).await;
    said(&home, "work", &["first", "second", "fifth"]);
    assert_eq!(told(&home, "work").len(), 1);
    let fork = conversation(&home, "home", "fourth");
    let [history, next] = fork.as_slice() else {
        panic!("{fork:?}");
    };
    let before = ["The first message", "You said: The first message"];
    has(history, &before, &["The second message"]);
    has(history, &["The third message"], &[]);
    has(next, &[], &["handoff", "The first message"]);
    let shown = handoffs(&home);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0]["threadId"], FORK);
    assert_eq!(shown[0]["toProviderInstanceId"], "claude_home");
    drop(path);
    let problems = stop(&home, server).await;
    assert_eq!(problems, Vec::<String>::new());
}

/// Deletes the file of the one conversation that ends with this message.
fn lose(home: &Home, account: &str, last: &str) {
    let end = format!("The {last} message");
    let projects = config_folder(home, account).join("projects");
    let folders = std::fs::read_dir(projects).expect("conversations");
    let files = folders.flat_map(|folder| {
        let folder = folder.expect("a folder").path();
        std::fs::read_dir(folder).expect("a folder")
    });
    let files = files.map(|file| file.expect("a file").path());
    let lost: Vec<PathBuf> = files
        .filter(|file| {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            text.contains(&end)
        })
        .collect();
    let [lost] = lost.as_slice() else {
        panic!("{lost:?}");
    };
    std::fs::remove_file(lost).expect("a file");
}

#[tokio::test]
async fn a_fork_that_lost_its_session_is_told_everything() {
    let home = Home::new();
    use_two_accounts(&home);
    repository(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let point = two_turns(&mut path).await;
    path.fork(THREAD, FORK, point).await;
    path.turn(FORK, "third", None).await;
    drop(path);
    let problems = stop(&home, server).await;
    assert_eq!(problems, Vec::<String>::new());
    lose(&home, "work", "third");

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.turn(FORK, "fourth", None).await;
    let fork = conversation(&home, "work", "fourth");
    assert_eq!(fork.len(), 1, "{fork:?}");
    let before = [
        "The first message",
        "You said: The first message",
        "The third message",
        "You said: The third message",
        "The fourth message",
    ];
    has(&fork[0], &before, &["The second message"]);
    // The source's own conversation is still there.
    path.turn(THREAD, "fifth", None).await;
    said(&home, "work", &["first", "second", "fifth"]);
    drop(path);
    let problems = stop(&home, server).await;
    let [problem] = problems.as_slice() else {
        panic!("{problems:?}");
    };
    assert!(problem.contains("the agent lost its session"), "{problem}");
}

impl Steps<'_> {
    /// Takes back what came after this checkpoint, the last turn being `gone`.
    async fn rewind(&mut self, name: &str, to: &Value, gone: &str) {
        let thread = to["threadId"].as_str().expect("a thread");
        let mut watch = Watch::open_thread(self.home, &mut self.client, thread).await;
        self.dispatch(json!({
            "type": "checkpoint.rollback", "commandId": format!("command-{name}"),
            "threadId": thread, "scopeId": to["scopeId"], "checkpointId": to["id"],
            "restoreFiles": false,
        }))
        .await;
        let done =
            |items: &[Value]| Watch::run_status(items, gone).as_deref() == Some("rolled_back");
        watch.until(&mut self.client, name, done).await;
    }

    async fn checkpoint(&mut self, thread: &str, run: &str) -> Value {
        let mut watch = Watch::open_thread(self.home, &mut self.client, thread).await;
        watch.captured(&mut self.client, run).await
    }
}

#[tokio::test]
async fn a_fork_takes_its_own_turns_back() {
    let home = Home::new();
    use_two_accounts(&home);
    repository(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let point = two_turns(&mut path).await;
    path.fork(THREAD, FORK, point).await;
    let third = path.turn(FORK, "third", None).await;
    let fourth = path.turn(FORK, "fourth", None).await;
    let after = path.checkpoint(FORK, &third).await;
    path.checkpoint(FORK, &fourth).await;
    path.rewind("back", &after, &fourth).await;
    let fifth = path.turn(FORK, "fifth", None).await;
    said(&home, "work", &["first", "third", "fifth"]);

    // To before its first own message: what it inherited stays.
    path.checkpoint(FORK, &fifth).await;
    let start = { Stored::read(&home).events.into_iter() }
        .filter(|(kind, _)| kind == "checkpoint.captured")
        .map(|(_, checkpoint)| checkpoint)
        .find(|checkpoint| checkpoint["threadId"] == FORK && checkpoint["ordinalWithinScope"] == 0)
        .expect("the fork's baseline");
    path.rewind("start", &start, &fifth).await;
    path.turn(FORK, "sixth", None).await;
    said(&home, "work", &["first", "sixth"]);
    path.turn(THREAD, "seventh", None).await;
    said(&home, "work", &["first", "second", "seventh"]);
    drop(path);
    let problems = stop(&home, server).await;
    assert_eq!(problems, Vec::<String>::new());
}

#[tokio::test]
async fn a_side_chat_is_merged_back() {
    const SIDE: &str = "thread-side";
    let home = Home::new();
    use_two_accounts(&home);
    repository(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    two_turns(&mut path).await;
    // Right after the turn: both wait for its checkpoint.
    path.dispatch(json!({
        "type": "thread.fork", "createdBy": "user", "creationSource": "web",
        "commandId": "command-side", "sourceThreadId": THREAD, "targetThreadId": SIDE,
        "sourcePoint": {"type": "latest_stable"}, "sideChat": true,
    }))
    .await;
    path.turn(SIDE, "third", None).await;
    path.dispatch(json!({
        "type": "thread.merge_back", "createdBy": "user", "creationSource": "web",
        "commandId": "command-merge", "sourceThreadId": SIDE, "targetThreadId": THREAD,
        "sourcePoint": {"type": "latest_stable"},
    }))
    .await;
    path.turn(THREAD, "fourth", None).await;
    path.turn(SIDE, "fifth", None).await;

    let own = conversation(&home, "work", "fourth");
    assert_eq!(own.len(), 3, "{own:?}");
    let aside = [
        "The third message",
        "You said: The third message",
        "The fourth message",
    ];
    has(&own[2], &aside, &["The second message"]);
    let side = conversation(&home, "work", "fifth");
    assert_eq!(side.len(), 4, "{side:?}");
    has(&side[1], &["The second message"], &[]);
    has(&side[2], &["The third message"], &["You said"]);
    has(&side[3], &["The fifth message"], &["The fourth message"]);
    drop(path);
    let problems = stop(&home, server).await;
    assert_eq!(problems, Vec::<String>::new());
}

#[tokio::test]
async fn a_fork_works_in_the_worktree_and_outlives_its_source() {
    let home = Home::new();
    use_two_accounts(&home);
    repository(&home);
    let tree = home.path().join("tree");
    let folder = tree.display().to_string();
    git(&home, &["worktree", "add", "-q", "-b", "feature", &folder]);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    path.dispatch(json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": "command-thread", "threadId": THREAD, "projectId": PROJECT,
        "title": "A thread",
        "modelSelection": {"instanceId": "claude_work", "model": "claude-sonnet-4-6"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": "feature", "worktreePath": folder,
    }))
    .await;
    path.turn(THREAD, "first", None).await;
    path.fork(THREAD, FORK, json!({"type": "latest_stable"}))
        .await;
    path.dispatch(json!({
        "type": "thread.delete", "commandId": "command-delete", "threadId": THREAD,
    }))
    .await;
    // The fork's first turn copies the conversation of a thread that is gone.
    let write = json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": "command-write", "threadId": FORK, "messageId": "message-write",
        "text": "write made.txt", "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    });
    path.dispatch(write).await;
    let run = path.run_of("write");
    let mut watch = Watch::open_thread(&home, &mut path.client, FORK).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    path.checkpoint(FORK, &run).await;
    assert!(tree.join("made.txt").exists());
    assert!(!home.project().join("made.txt").exists());
    let all = told(&home, "work");
    let copied = all.iter().any(|prompts| {
        let [first, second] = prompts.as_slice() else {
            return false;
        };
        first == "The first message" && second == "write made.txt"
    });
    assert!(copied, "{all:?}");
    drop(path);
    let mut problems = stop(&home, server).await;
    // Deleting a thread asks for these two, which nobody has built.
    let unbuilt = ["preview.cleanup", "thread-content.purge"];
    problems.retain(|line| !unbuilt.iter().any(|effect| line.contains(effect)));
    assert_eq!(problems, Vec::<String>::new());
}
