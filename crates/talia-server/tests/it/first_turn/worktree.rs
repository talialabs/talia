//! "New worktree" in the composer: the thread's agent works in a new worktree
//! on a branch of its own.

use std::process::Command;

use super::*;

/// The project with one commit on `main`.
fn make_repository(home: &Home) {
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

fn git(folder: &Path, args: &[&str]) -> String {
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
    let branch = setup["branch"].as_str().expect("a branch");
    assert!(branch.starts_with("t3/"), "{branch}");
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
