//! The server is killed while git fills the worktree of a thread. The next one
//! works in no such tree and deletes nothing of it, and makes the worktree again
//! once a person has removed it.

use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use super::restarts::steps;
use super::undo::{three_turns, undo_to};
use super::worktree::{git, make_repository};
use super::*;

const COMMAND: &str = "worktree remove -f -f";

/// The project with a file that git writes through a filter, which kills the
/// server and git once [`arm`] said so.
fn repository(home: &Home) {
    make_repository(home);
    let marker = home.path().join("kill");
    let ours = rustix::process::getpgrp().as_raw_nonzero();
    let filter = home.path().join("filter.sh");
    let script = format!(
        "#!/bin/sh\nif [ -e '{marker}' ]; then\n  read server < '{marker}'\n  rm '{marker}'\n  \
         [ $(ps -o pgid= -p $$) = {ours} ] && exit 1\n  kill -9 $server\n  kill -9 0\nfi\ncat\n",
        marker = marker.display(),
    );
    std::fs::write(&filter, script).expect("the filter");
    let may_run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&filter, may_run).expect("the filter");
    let project = home.project();
    std::fs::write(project.join(".gitattributes"), "z.txt filter=slow\n").expect("a file");
    std::fs::write(project.join("z.txt"), "last\n").expect("a file");
    git(&project, &["add", "."]);
    git(
        &project,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@localhost",
            "commit",
            "-qm",
            "Filtered",
        ],
    );
    let filter = filter.display().to_string();
    git(&project, &["config", "filter.slow.smudge", &filter]);
}

/// The next checkout of the file takes the server with it.
fn arm(home: &Home, server: &Server) {
    let line = format!("{}\n", server.pid());
    std::fs::write(home.path().join("kill"), line).expect("the marker");
}

/// Waits for the server that the filter kills.
async fn died(server: Server) {
    let pid = server.pid().to_string();
    // Ended and not yet collected. A Mac has no `/proc`.
    let zombie = || {
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output();
        ps.expect("ps").stdout.trim_ascii_start().starts_with(b"Z")
    };
    let ended = async {
        // What the server started may still hold its output.
        while !zombie() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let ended = tokio::time::timeout(PATIENCE, ended).await;
    assert!(ended.is_ok(), "the server lives:\n{}", server.log.text());
    server.kill().await;
}

/// As `git worktree add` leaves it when it is killed.
fn assert_half(tree: &Path) {
    assert!(tree.join(".git").is_file(), "{}", tree.display());
    assert!(!tree.join("z.txt").exists());
    let record = git_folder(tree);
    assert!(record.join("locked").is_file() && !record.join("index").exists());
}

fn git_folder(tree: &Path) -> PathBuf {
    let file = std::fs::read_to_string(tree.join(".git")).expect("the checkout");
    file.trim_start_matches("gitdir: ").trim_end().into()
}

/// The sentences with the command, wherever they are stored.
fn said(stored: &Stored) -> Vec<String> {
    fn texts<'a>(value: &'a Value, into: &mut Vec<&'a str>) {
        match value {
            Value::String(text) => into.push(text),
            Value::Array(items) => items.iter().for_each(|item| texts(item, into)),
            Value::Object(fields) => fields.values().for_each(|item| texts(item, into)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    for (_, payload) in &stored.events {
        texts(payload, &mut all);
    }
    for (_, _, error) in &stored.effects {
        all.extend(error.as_deref());
    }
    let all = all.into_iter().filter(|text| text.contains(COMMAND));
    all.map(str::to_owned).collect()
}

/// Does what the sentence says.
fn run_the_command(home: &Home, sentence: &str) {
    let command = sentence.split('`').nth(1).expect("a command");
    let done = Command::new("/bin/sh")
        .args(["-euc", command])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("a shell");
    assert!(done.status.success(), "{command}: {done:?}");
}

/// Sends a message to a thread whose worktree cannot be used, and returns what
/// it is told.
async fn refused(path: &mut Steps<'_>, watch: &mut Watch<'_>, name: &str) -> String {
    let before = said(&Stored::read(path.home)).len();
    let run = path.send(name, &format!("write {name}.txt")).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    let mut said = said(&Stored::read(path.home));
    assert!(said.len() > before, "no sentence:\n{}", path.trouble());
    said.pop().expect("a sentence")
}

async fn works(path: &mut Steps<'_>, watch: &mut Watch<'_>, name: &str, tree: &Path) {
    let run = path.send(name, &format!("write {name}.txt")).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    watch.captured(&mut path.client, &run).await;
    assert!(tree.join(".git").is_file(), "{}", path.trouble());
    for file in ["one.txt", "z.txt", &format!("{name}.txt")] {
        assert!(tree.join(file).is_file(), "{file}:\n{}", path.trouble());
    }
}

/// What a terminal in `tree` tells.
async fn terminal_says(path: &mut Steps<'_>, tree: &Path) -> String {
    let folder = tree.display().to_string();
    let input = json!({
        "threadId": THREAD, "terminalId": "term-1", "cwd": folder, "worktreePath": folder,
        "env": {"T3CODE_TERMINAL_SHELL": "/bin/sh"},
    });
    let id = path.client.request("terminal.attach", input).await;
    let read = async {
        loop {
            let message = talia_json::stringify(&path.client.next(&id).await);
            if message.contains(COMMAND) {
                break message;
            }
        }
    };
    let told = tokio::time::timeout(PATIENCE, read).await;
    told.unwrap_or_else(|_| panic!("the terminal says nothing:\n{}", path.trouble()))
}

/// All that a request is answered, up to its end.
async fn answered(path: &mut Steps<'_>, method: &str, payload: Value) -> String {
    let id = path.client.request(method, payload).await;
    let read = async {
        let mut all = String::new();
        loop {
            let message = path.client.next(&id).await;
            all.push_str(&talia_json::stringify(&message));
            if message["_tag"] == "Exit" {
                break all;
            }
        }
    };
    let told = tokio::time::timeout(PATIENCE, read).await;
    told.unwrap_or_else(|_| panic!("{method} does not end:\n{}", path.trouble()))
}

/// The git panel commits, pulls and switches nothing there, also once the lock of
/// the killed git is gone, as git's own message asks. Each file that was not
/// written would be committed as deleted.
async fn git_panel_refuses(home: &Home, path: &mut Steps<'_>, tree: &Path, branch: &str) {
    std::fs::remove_file(git_folder(tree).join("index.lock")).expect("the lock");
    git(&home.project(), &["branch", "other", branch]);
    let head = git(tree, &["rev-parse", "HEAD"]);
    let left = contents(tree);
    let folder = tree.display().to_string();
    let requests = [
        (
            "git.runStackedAction",
            json!({
                "actionId": "action-half", "cwd": folder, "action": "commit",
                "commitMessage": "Half",
            }),
        ),
        ("vcs.pull", json!({"cwd": folder})),
        ("vcs.switchRef", json!({"cwd": folder, "refName": "other"})),
    ];
    let mut let_through = Vec::new();
    for (method, payload) in requests {
        let told = answered(path, method, payload).await;
        if !told.contains("git did not finish checking out this worktree") {
            let_through.push(format!("{method}: {told}"));
        }
    }
    assert!(let_through.is_empty(), "{let_through:#?}");
    assert_eq!(git(tree, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(tree, &["branch", "--show-current"]), branch);
    assert_eq!(contents(tree), left, "something in the tree changed");
}

/// Everything in a folder, with the contents.
fn contents(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).expect("a folder") {
        let path = entry.expect("an entry").path();
        match path.is_dir() {
            true => found.extend(contents(&path)),
            false => {
                let bytes = std::fs::read(&path).expect("a file");
                found.push((path, bytes));
            }
        }
    }
    found.sort();
    found
}

#[tokio::test]
async fn a_half_worktree_of_a_killed_server_is_left_to_a_person() {
    let home = Home::new();
    use_fake_claude(&home);
    repository(&home);

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project().await;
    let (_, checkpoints) = three_turns(&mut path).await;
    let tree: PathBuf = {
        let made = git(&home.project(), &["worktree", "list", "--porcelain"]);
        let last = made
            .lines()
            .rev()
            .find_map(|it| it.strip_prefix("worktree "));
        last.expect("a worktree").into()
    };
    let branch = git(&tree, &["branch", "--show-current"]);

    // Killed while the next message makes the worktree again.
    std::fs::remove_dir_all(&tree).expect("the worktree");
    arm(&home, &server);
    let message = json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": "command-cut", "threadId": THREAD, "messageId": "message-cut",
        "text": "write cut.txt", "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    });
    path.client
        .request("orchestration.dispatchCommand", message)
        .await;
    // A request of a client that leaves is given up.
    let Steps { client, .. } = path;
    died(server).await;
    drop(client);
    assert_half(&tree);
    let left = contents(&tree);

    // The thread can be read, and each use of the tree says what to do.
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let diff = json!({"threadId": THREAD, "toTurnCount": 3});
    let diff = path
        .client
        .call::<OrchestrationGetFullThreadDiffRpc>(diff)
        .await;
    let diff = diff.unwrap_or_else(|| panic!("no diff:\n{}", path.trouble()));
    assert!(diff.diff.contains("third.txt"), "{}", diff.diff);
    let diff = json!({"threadId": THREAD, "fromTurnCount": 1, "toTurnCount": 2});
    let diff = path.client.call::<OrchestrationGetTurnDiffRpc>(diff).await;
    assert!(diff.is_some(), "{}", path.trouble());

    let sentence = refused(&mut path, &mut watch, "fourth").await;
    let start = "git did not finish checking out this worktree. Move what is yours out of it";
    assert!(sentence.contains(start), "{sentence}");
    assert!(
        sentence.contains("the next message makes it again"),
        "{sentence}"
    );
    assert!(sentence.contains("wait for it"), "{sentence}");

    let told = terminal_says(&mut path, &tree).await;
    assert!(told.contains("git did not finish checking out"), "{told}");

    let before = said(&Stored::read(&home)).len();
    let answer = path
        .client
        .call::<OrchestrationDispatchCommandRpc>(undo_to(&checkpoints[1], "undo-half"))
        .await;
    match answer {
        None => {
            let report = format!("{}", path.client.report);
            assert!(report.contains(COMMAND), "{report}");
        }
        Some(_) => {
            let told = |stored: &Stored| said(stored).len() > before;
            super::restarts::stored_until(&mut path, &mut watch, "the undo's sentence", told).await;
        }
    }
    assert_eq!(contents(&tree), left, "something in the tree changed");
    git_panel_refuses(&home, &mut path, &tree, &branch).await;

    run_the_command(&home, &sentence);
    assert!(!tree.exists());
    works(&mut path, &mut watch, "fifth", &tree).await;
    assert_eq!(git(&tree, &["branch", "--show-current"]), branch);

    // Killed once more, and the person moves the folder away.
    std::fs::remove_dir_all(&tree).expect("the worktree");
    arm(&home, &server);
    let message = json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": "command-cut-again", "threadId": THREAD,
        "messageId": "message-cut-again", "text": "write cut.txt", "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    });
    path.client
        .request("orchestration.dispatchCommand", message)
        .await;
    // A request of a client that leaves is given up.
    let Steps { client, .. } = path;
    died(server).await;
    drop(client);
    assert_half(&tree);
    let moved = home.path().join("moved");
    std::fs::rename(&tree, &moved).expect("the folder");
    let kept = contents(&moved);

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    watch = Watch::open(&home, &mut path.client).await;
    let sentence = refused(&mut path, &mut watch, "sixth").await;
    let start = "git still holds the unfinished worktree of this thread";
    assert!(sentence.contains(start), "{sentence}");
    assert!(!sentence.contains("Move that folder"), "{sentence}");
    assert!(!tree.exists(), "{}", path.trouble());
    run_the_command(&home, &sentence);
    works(&mut path, &mut watch, "seventh", &tree).await;
    assert_eq!(git(&tree, &["branch", "--show-current"]), branch);
    assert_eq!(contents(&moved), kept, "the moved folder changed");

    path.dispatch(json!({
        "type": "thread.archive", "commandId": "command-archive", "threadId": THREAD,
    }))
    .await;
    path.dispatch(json!({
        "type": "thread.delete", "commandId": "command-delete", "threadId": THREAD,
    }))
    .await;
    drop(path);
    server.stop().await;
}

/// The launch never bound its half worktree to the thread, so nothing works in
/// it, and it stays.
#[tokio::test]
async fn a_launch_that_was_cut_off_leaves_its_half_worktree_alone() {
    let home = Home::new();
    use_fake_claude(&home);
    repository(&home);

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project().await;
    arm(&home, &server);
    let new = json!({"type": "worktree", "baseRef": "main"});
    path.client
        .request(
            "orchestration.launchThread",
            launch_input("cut", "write cut.txt", new),
        )
        .await;
    let Steps { client, .. } = path;
    died(server).await;
    drop(client);
    let list = git(&home.project(), &["worktree", "list", "--porcelain"]);
    let last = list
        .lines()
        .rev()
        .find_map(|it| it.strip_prefix("worktree "));
    let tree: PathBuf = last.expect("a worktree").into();
    assert_half(&tree);
    let left = contents(&tree);

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.send("next", "write next.txt").await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    watch.captured(&mut path.client, &run).await;
    assert_eq!(contents(&tree), left, "{}", path.trouble());
    let stored = Stored::read(&home);
    let in_the_half = stored.events.iter().any(|(kind, payload)| {
        kind.starts_with("thread.") && payload["worktreePath"] == tree.display().to_string()
    });
    assert!(!in_the_half, "{}", path.trouble());
    // The thread has no worktree, and works in the project's folder.
    assert!(
        home.project().join("next.txt").exists(),
        "{}",
        path.trouble()
    );
    path.dispatch(json!({
        "type": "thread.delete", "commandId": "command-delete", "threadId": THREAD,
    }))
    .await;
    drop(path);
    server.stop().await;
    assert_eq!(contents(&tree), left);
}
