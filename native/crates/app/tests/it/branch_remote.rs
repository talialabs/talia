//! The list of branches of a thread that has started, with a real repository: what is only on the
//! remote, and what another worktree has checked out. The remote is a folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::{App, Main};
use talia_native_testing::{Home, PROJECT, Server, call};

use crate::server::until;
use crate::settle;
use crate::threads::on_a_real_server;

fn git(folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args([
            "-c",
            "user.name=Keeper",
            "-c",
            "user.email=keeper@example.com",
        ])
        .args(args)
        .current_dir(folder)
        .output()
        .expect("git runs");
    assert!(done.status.success(), "git {args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

fn lamp(folder: &Path) -> String {
    std::fs::read_to_string(folder.join("lamp.txt")).expect("the lamp")
}

fn write_lamp(folder: &Path, words: &str) {
    std::fs::write(folder.join("lamp.txt"), words).expect("the lamp is written");
}

/// The project on `main`, with a remote that has a branch `topic` the project has not: its lamp
/// says something else.
fn with_a_remote(home: &Home) -> PathBuf {
    let project = home.path().join("project");
    let remote = home.path().join("remote.git");
    git(&project, &["init", "-q", "-b", "main"]);
    write_lamp(&project, "main\n");
    git(&project, &["add", "lamp.txt"]);
    git(&project, &["commit", "-q", "-m", "first"]);
    git(home.path(), &["init", "-q", "--bare", "remote.git"]);
    let remote = remote.display().to_string();
    git(&project, &["remote", "add", "origin", &remote]);
    git(&project, &["push", "-q", "origin", "main"]);
    git(&project, &["switch", "-q", "-c", "topic"]);
    write_lamp(&project, "topic\n");
    git(&project, &["commit", "-q", "-am", "the colleague's"]);
    git(&project, &["push", "-q", "origin", "topic"]);
    git(&project, &["switch", "-q", "main"]);
    git(&project, &["branch", "-q", "-D", "topic"]);
    project
}

/// A thread that has started on `main`, open, with its list of branches under its field.
fn listed(tokio: &tokio::runtime::Runtime, home: &Home) -> (Runtime<App>, Server) {
    let (mut runtime, server, session) = on_a_real_server(tokio, home);
    let command = json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": "command-lamp", "threadId": "lamp-thread", "projectId": PROJECT,
        "title": "Lamp", "runtimeMode": "full-access", "interactionMode": "default",
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
        "branch": "main", "worktreePath": null,
    });
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &command));
    until(&mut runtime, "the thread", |runtime| {
        main_of(runtime).view.shell.thread("lamp-thread").is_some()
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_thread("lamp-thread");
    });
    until(&mut runtime, "the folder's branch", |runtime| {
        runtime.find("branch").is_some()
    });
    runtime.click("branch");
    settle(&mut runtime);
    until(&mut runtime, "the branches", |runtime| {
        let mut all = runtime.elements().into_iter();
        // Open to a press once the server has said what the session may do.
        all.any(|one| one.key.as_deref() == Some("branch:main") && !one.disabled)
    });
    (runtime, server)
}

fn main_of(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

/// The folder and the branch the server has of the thread.
fn row(runtime: &Runtime<App>) -> (String, Option<String>) {
    let row = main_of(runtime).view.shell.thread("lamp-thread");
    let row = row.expect("the thread's row");
    (row.cwd.clone(), row.branch.clone())
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The folder is on a new local `topic` that is the remote's, and follows it.
fn has_the_remote_s_topic(runtime: &mut Runtime<App>, project: &Path) {
    until(runtime, "the checkout of topic", |_| {
        git(project, &["symbolic-ref", "--short", "HEAD"]) == "topic"
    });
    assert_eq!(
        git(project, &["rev-parse", "HEAD"]),
        git(project, &["rev-parse", "refs/remotes/origin/topic"]),
        "taken at the remote's commit"
    );
    assert_eq!(
        git(project, &["rev-parse", "--abbrev-ref", "topic@{upstream}"]),
        "origin/topic"
    );
    assert_eq!(lamp(project), "topic\n");
    until(runtime, "the thread's branch", |runtime| {
        row(runtime).1.as_deref() == Some("topic")
    });
}

#[test]
fn return_on_the_name_of_a_remote_branch_takes_it_from_the_remote() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let project = with_a_remote(&home);
    let (mut runtime, server) = listed(&tokio, &home);

    runtime.click("ref-search");
    type_in(&mut runtime, "topic");
    // The offer of a new ref comes with the server's answer to the search.
    until(&mut runtime, "the search's answer", |runtime| {
        runtime.find("create-ref").is_some()
    });
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    has_the_remote_s_topic(&mut runtime, &project);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_list_has_the_remote_s_branches_and_a_press_takes_one() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let project = with_a_remote(&home);
    let (mut runtime, server) = listed(&tokio, &home);

    assert!(runtime.find("branch:origin/topic").is_some());
    runtime.click("branch:origin/topic");
    settle(&mut runtime);
    has_the_remote_s_topic(&mut runtime, &project);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn changed_files_stay_when_git_refuses_the_remote_s_branch() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let project = with_a_remote(&home);
    let head = git(&project, &["rev-parse", "HEAD"]);
    write_lamp(&project, "mine, not committed\n");
    let (mut runtime, server) = listed(&tokio, &home);

    assert!(runtime.find("branch:origin/topic").is_some());
    runtime.click("branch:origin/topic");
    settle(&mut runtime);
    until(&mut runtime, "what git refuses", |runtime| {
        let notices = main_of(runtime).notices_said();
        notices.iter().any(|one| one.1 == "Failed to switch ref.")
    });
    assert_eq!(lamp(&project), "mine, not committed\n");
    assert_eq!(git(&project, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(git(&project, &["rev-parse", "HEAD"]), head);
    assert_eq!(row(&runtime).1.as_deref(), Some("main"));
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_branch_of_another_worktree_is_listed_and_takes_the_thread_there() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let project = with_a_remote(&home);
    let oil = home.path().join("oil");
    let worktree = oil.display().to_string();
    git(&project, &["worktree", "add", "-q", "-b", "oil", &worktree]);
    let (mut runtime, server) = listed(&tokio, &home);

    let line = runtime.elements().into_iter();
    let mut line = line.filter(|one| one.key.as_deref() == Some("branch:oil"));
    let words = line.next().and_then(|one| one.accessible_name);
    assert_eq!(words.as_deref(), Some("oil, worktree"));
    runtime.click("branch:oil");
    settle(&mut runtime);
    until(&mut runtime, "the thread in the worktree", |runtime| {
        let (cwd, branch) = row(runtime);
        branch.as_deref() == Some("oil") && Path::new(&cwd).ends_with("oil")
    });
    assert_eq!(git(&project, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(git(&oil, &["symbolic-ref", "--short", "HEAD"]), "oil");
    drop(runtime);
    tokio.block_on(server.kill());
}
