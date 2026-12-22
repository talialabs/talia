//! "New worktree" in the composer: the thread's agent works in a new worktree
//! on a branch of its own.

use std::process::Command;

use super::*;

/// The project with one commit on `main`.
pub(super) fn make_repository(home: &Home) {
    let script = "git init -q -b main && echo one > one.txt && git add . \
        && git -c user.name=Test -c user.email=test@localhost commit -qm One";
    let made = Command::new("/bin/sh")
        .args(["-euc", script])
        .current_dir(home.project())
        .env("HOME", home.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("a shell");
    assert!(made.success());
}

/// `count` repositories of their own inside the project's folder.
pub(super) fn nested_repositories(home: &Home, count: usize) {
    let script = format!(
        "for n in $(seq 1 {count}); do git init -q -b main r$n \
           && git -C r$n -c user.name=Test -c user.email=test@localhost \
                commit -qm One --allow-empty; done"
    );
    let made = Command::new("/bin/sh")
        .args(["-euc", &script])
        .current_dir(home.project())
        .env("HOME", home.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("a shell");
    assert!(made.success());
}

pub(super) fn git(folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args(args)
        .current_dir(folder)
        .output()
        .expect("git");
    assert!(done.status.success(), "{done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

/// The newest snapshot of the thread's setup.
async fn setup(client: &mut Client) -> Value {
    let id = client
        .request("subscribeWorktreeSetup", json!({"threadId": THREAD}))
        .await;
    client.next(&id).await["values"][0].clone()
}

#[tokio::test]
async fn a_thread_launched_into_a_new_worktree() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let project = home.project();
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;

    // A branch that is taken is refused before there is a thread.
    let taken = json!({"type": "worktree", "baseRef": "main", "branch": "main"});
    let id = path
        .client
        .request(
            "orchestration.launchThread",
            launch_input("taken", "Hello", taken),
        )
        .await;
    let refused = talia_json::stringify(&path.client.next(&id).await);
    let why = r#"Branch \"main\" already exists in project \"A project\"."#;
    assert!(refused.contains(why), "{refused}");
    let stored = Stored::read(&home).events;
    assert!(stored.iter().all(|(kind, _)| kind != "thread.created"));

    let new = json!({"type": "worktree", "baseRef": "main", "startFromOrigin": true});
    let first = path.launch_in("first", "write first.txt", new).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let second = path.send("second", "write second.txt").await;
    let end = watch.ended(&mut path.client, &second).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let checkpoint = watch.captured(&mut path.client, &second).await;
    assert_eq!(checkpoint["status"], "ready", "{checkpoint}");

    let setup = setup(&mut path.client).await;
    assert_eq!(setup["phase"], "done", "{setup}");
    let worktree = setup["worktreePath"].as_str().expect("a worktree");
    let begun_as = setup["branch"].as_str().expect("a branch");
    assert!(begun_as.starts_with("t3/"), "{begun_as}");
    // What the model called it, before the agent started.
    let branch = "t3/parity-branch";
    let folder = Path::new(worktree);
    assert!(
        folder.starts_with(home.base_dir().join("worktrees")),
        "{worktree}"
    );
    assert_eq!(git(folder, &["branch", "--show-current"]), branch);
    assert_eq!(git(&project, &["branch", "--show-current"]), "main");
    for file in ["one.txt", "first.txt", "second.txt"] {
        assert!(folder.join(file).is_file(), "{file}\n{}", path.trouble());
    }
    assert!(!project.join("first.txt").exists());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    let stored = Stored::read(&home);
    let mut problems = stored.problems(&log.text());
    // The refusal above.
    problems.retain(|line| !line.contains("command-taken"));
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
    let recorded = stored.events.iter().rev().find_map(|(kind, payload)| {
        (kind == "thread.metadata-updated" || kind == "thread.updated").then_some(payload)
    });
    let recorded = recorded.expect("an update of the thread");
    assert_eq!(recorded["worktreePath"], worktree, "{recorded}");
    assert_eq!(recorded["branch"], branch, "{recorded}");
}

/// A project whose worktrees cannot be made: a file is where they belong.
async fn launch_without_room<'a>(home: &'a Home, server: &'a Server, input: Value) -> Steps<'a> {
    let worktrees = home.base_dir().join("worktrees");
    std::fs::remove_dir(&worktrees).expect("an empty folder");
    std::fs::write(&worktrees, "").expect("a file");
    let mut path = Steps {
        client: Client::connect(server).await,
        home,
        server,
    };
    path.create_project().await;
    let launched = path.client.call::<OrchestrationLaunchThreadRpc>(input);
    let launched = launched.await.is_some();
    assert!(launched, "{}\n{}", path.client.report, path.trouble());
    path
}

fn message(name: &str) -> Value {
    json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": format!("command-{name}"), "threadId": THREAD,
        "messageId": format!("message-{name}"), "text": "write next.txt", "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    })
}

/// No run carries the failure, so the message itself is refused.
#[tokio::test]
async fn after_an_empty_launch_failed_no_message_runs_in_the_project() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let server = Server::start(&home).await;
    let new = json!({"type": "worktree", "baseRef": "main"});
    let mut input = launch_input("empty", "Nothing yet", new);
    input.as_object_mut().unwrap().remove("initialMessage");
    let mut path = launch_without_room(&home, &server, input).await;

    let id = path
        .client
        .request("orchestration.dispatchCommand", message("next"))
        .await;
    let refused = talia_json::stringify(&path.client.next(&id).await);
    let why = "This thread's worktree could not be created, so it will not run in the project's own checkout.";
    assert!(refused.contains(why), "{refused}\n{}", path.trouble());
    let stored = Stored::read(&home).events;
    assert!(stored.iter().all(|(kind, _)| kind != "run.created"));
    assert!(!home.project().join("next.txt").exists());
    drop(path);
    server.stop().await;
}

/// The run carries the failure, and the next message waits behind it.
#[tokio::test]
async fn after_a_launch_failed_the_next_message_waits() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let server = Server::start(&home).await;
    let new = json!({"type": "worktree", "baseRef": "main"});
    let input = launch_input("first", "write first.txt", new);
    let mut path = launch_without_room(&home, &server, input).await;
    let first = path.run_of("first");
    let mut watch = Watch::open(&home, &mut path.client).await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    let failed = setup(&mut path.client).await;
    assert_eq!(failed["phase"], "failed", "{failed}");

    path.dispatch(message("next")).await;
    let next = path.run_of("next");
    assert_eq!(Stored::read(&home).run(&next), ["queued"]);
    for file in ["first.txt", "next.txt"] {
        assert!(!home.project().join(file).exists(), "{file}");
    }
    drop(path);
    server.stop().await;
}

/// `t3_worktree_handoff`: the agent moves its own thread, the move ends its
/// turn, and the thread goes on in the new worktree. What was not committed in
/// the project's folder stays there.
#[tokio::test]
async fn an_agent_moves_its_thread_into_a_worktree() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let project = home.project();
    std::fs::write(project.join("one.txt"), "changed\n").expect("a file");
    std::fs::write(project.join("new.txt"), "new\n").expect("a file");
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    path.send("first", r#"call t3_worktree_handoff {"branch":"moved"}"#)
        .await;
    let follow_up = format!("run:thread:{THREAD}:ordinal:2");
    let end = watch.ended(&mut path.client, &follow_up).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let stored = Stored::read(&home);
    let all = |kind: &'static str| stored.events.iter().filter(move |event| event.0 == kind);
    let moved = all("thread.metadata-updated")
        .filter_map(|(_, payload)| payload["worktreePath"].as_str())
        .next_back()
        .unwrap_or_else(|| panic!("the thread did not move:\n{}", path.trouble()));
    assert_eq!(
        git(Path::new(moved), &["branch", "--show-current"]),
        "moved"
    );
    let resumed = all("message.updated").any(|(_, payload)| {
        let text = payload["text"].as_str().unwrap_or_default();
        payload["runId"] == follow_up && text.starts_with("Handoff succeeded.")
    });
    assert!(resumed, "{}", path.trouble());
    let attached: Vec<&str> = all("provider-session.attached")
        .filter_map(|(_, payload)| payload["cwd"].as_str())
        .collect();
    assert_eq!(attached.last(), Some(&moved), "{}", path.trouble());
    let read = |file: &str| std::fs::read_to_string(project.join(file)).expect("a file");
    assert_eq!(read("one.txt"), "changed\n");
    assert_eq!(read("new.txt"), "new\n");
    // The agent goes on with its own conversation: its transcript went along.
    let sessions = home.path().join("home/.claude/sessions.jsonl");
    let started = std::fs::read_to_string(sessions).expect("the sessions");
    let again = started.lines().last().unwrap_or_default();
    assert!(again.contains("--resume"), "{started}");

    // The other two tools, from the worktree.
    for (name, call) in [
        ("status", "call t3_worktree_status {}"),
        ("list", "call t3_worktree_list {\"refKind\":\"local\"}"),
    ] {
        let run = path.send(name, call).await;
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    let stored = Stored::read(&home);
    let said: String = stored
        .events
        .iter()
        .filter(|(kind, payload)| kind == "message.updated" && payload["role"] == "assistant")
        .filter_map(|(_, payload)| payload["text"].as_str())
        .collect();
    assert!(
        said.contains(r#""attached":true,"worktreePath":"#),
        "{said}"
    );
    assert!(said.contains(r#""name":"moved""#), "{said}");
    assert!(said.contains(r#""name":"main""#), "{said}");
    drop(path);
    server.stop().await;
}
