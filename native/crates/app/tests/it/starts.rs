//! Other ways to start a thread: without a project, from a pull request, in an earlier worktree.

use std::path::Path;
use std::process::Command;

use rune::{ElementInfo, Runtime};
use serde_json::json;
use talia_native::app::{App, Main};
use talia_native_testing::{Home, PROJECT, call};

use crate::server::until;
use crate::threads::on_a_real_server;
use crate::{enter, settle};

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

fn main_of(runtime: &Runtime<App>) -> &Main {
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.notice, None);
    main
}

fn element(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
}

/// Waits for the element and presses it.
fn press(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| {
        element(runtime, key).is_some_and(|one| !one.disabled)
    });
    runtime.click(key);
    settle(runtime);
}

fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    element(runtime, key)?.accessible_name
}

fn says(runtime: &mut Runtime<App>, key: &str, words: &str) {
    until(runtime, words, |runtime| {
        label(runtime, key).as_deref() == Some(words)
    });
}

fn new_thread(runtime: &mut Runtime<App>) -> String {
    press(runtime, "new-thread");
    until(runtime, "what to run it with", |runtime| {
        let main = main_of(runtime);
        main.new_draft().is_some() && main.selection().is_some_and(|one| !one.model.is_empty())
    });
    main_of(runtime)
        .thread_id()
        .expect("a new thread")
        .to_owned()
}

/// Sends the first message and waits for the list to have the thread: its folder and branch.
fn send(runtime: &mut Runtime<App>, thread: &str) -> (String, Option<String>) {
    runtime.click("message");
    enter(runtime, "Is the lamp on?");
    until(runtime, "the thread and its answer", |runtime| {
        let main = main_of(runtime);
        main.new_draft().is_none() && main.view.shell.thread(thread).is_some() && !main.is_running()
    });
    let row = main_of(runtime).view.shell.thread(thread).expect("a row");
    (row.cwd.clone(), row.branch.clone())
}

#[test]
fn a_thread_takes_the_worktree_the_branch_or_no_project_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let project = home.path().join("project");
    let oil = home.path().join("oil");
    git(&project, &["branch", "topic"]);
    git(&project, &["branch", "wick"]);
    git(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "oil",
            &oil.display().to_string(),
        ],
    );
    let (mut runtime, server, session) = on_a_real_server(&tokio, &home);
    let worktree = oil.display().to_string();
    let earlier = json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": "command-oil", "threadId": "oil-thread", "projectId": PROJECT,
        "title": "Oil", "runtimeMode": "full-access", "interactionMode": "default",
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
        "branch": "oil", "worktreePath": worktree,
    });
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &earlier));
    until(&mut runtime, "the earlier thread", |runtime| {
        main_of(runtime).view.shell.thread("oil-thread").is_some()
    });

    // The worktree of the project's last thread.
    let thread = new_thread(&mut runtime);
    press(&mut runtime, "env-mode");
    press(&mut runtime, "previous-worktree");
    says(&mut runtime, "env-mode", "Work in: Current worktree");
    says(&mut runtime, "branch", "Branch: oil");
    let (cwd, branch) = send(&mut runtime, &thread);
    assert_eq!(
        (cwd.as_str(), branch.as_deref()),
        (worktree.as_str(), Some("oil"))
    );

    // Another branch of the project's folder is checked out there.
    let thread = new_thread(&mut runtime);
    press(&mut runtime, "branch");
    press(&mut runtime, "ref:topic");
    says(&mut runtime, "branch", "Branch: topic");
    assert_eq!(git(&project, &["branch", "--show-current"]), "topic");
    let (cwd, branch) = send(&mut runtime, &thread);
    assert_eq!(cwd, project.display().to_string());
    assert_eq!(branch.as_deref(), Some("topic"));

    // A new branch of what was typed.
    let thread = new_thread(&mut runtime);
    press(&mut runtime, "branch");
    until(&mut runtime, "the list", |runtime| {
        runtime.find("ref:wick").is_some()
    });
    for letter in "new lamp".chars() {
        runtime.key(rune::Key::Text(letter.to_string()).into());
    }
    says(&mut runtime, "create-ref", "Create new ref \"new-lamp\"");
    press(&mut runtime, "create-ref");
    says(&mut runtime, "branch", "Branch: new-lamp");
    assert_eq!(git(&project, &["branch", "--show-current"]), "new-lamp");
    let (_, branch) = send(&mut runtime, &thread);
    assert_eq!(branch.as_deref(), Some("new-lamp"));

    // A new worktree from another base, found by its name.
    git(&project, &["checkout", "-q", "wick"]);
    git(
        &project,
        &["commit", "-q", "--allow-empty", "-m", "trimmed"],
    );
    let tip = git(&project, &["rev-parse", "HEAD"]);
    git(&project, &["checkout", "-q", "main"]);
    let thread = new_thread(&mut runtime);
    press(&mut runtime, "env-mode");
    press(&mut runtime, "mode:New worktree");
    press(&mut runtime, "base-branch");
    let remote = |runtime: &Runtime<App>| {
        label(runtime, "base-branch").is_some_and(|words| words.ends_with("(remote)"))
    };
    // The switch of the remote, pressed until it is off.
    if remote(&runtime) {
        press(&mut runtime, "from-origin");
    } else {
        press(&mut runtime, "from-origin");
        until(&mut runtime, "the remote", remote);
        press(&mut runtime, "from-origin");
    }
    until(&mut runtime, "the local branch", |runtime| !remote(runtime));
    for letter in "wic".chars() {
        runtime.key(rune::Key::Text(letter.to_string()).into());
    }
    until(&mut runtime, "the search", |runtime| {
        runtime.find("ref:wick").is_some() && runtime.find("ref:topic").is_none()
    });
    press(&mut runtime, "ref:wick");
    says(&mut runtime, "base-branch", "Base branch: From wick");
    send(&mut runtime, &thread);
    until(&mut runtime, "the worktree", |runtime| {
        let row = main_of(runtime).view.shell.thread(&thread);
        row.is_some_and(|row| row.worktree)
    });
    let cwd = main_of(&runtime)
        .view
        .shell
        .thread(&thread)
        .expect("a row")
        .cwd
        .clone();
    assert_eq!(git(Path::new(&cwd), &["rev-parse", "HEAD"]), tip);
    assert_eq!(git(&project, &["branch", "--show-current"]), "main");

    // Without a project: a folder of its own, and no git to choose.
    let thread = new_thread(&mut runtime);
    runtime.click("message");
    for letter in "Kept".chars() {
        runtime.key(rune::Key::Text(letter.to_string()).into());
    }
    press(&mut runtime, "no-project");
    until(&mut runtime, "no project", |runtime| {
        main_of(runtime).draft_is_scratch()
    });
    assert!(runtime.find("env-mode").is_none());
    assert_eq!(main_of(&runtime).thread_id(), Some(thread.as_str()));
    assert_eq!(main_of(&runtime).draft.text, "Kept");
    let scratch = main_of(&runtime)
        .scratch_root()
        .expect("a folder")
        .to_owned();
    let (cwd, branch) = send(&mut runtime, &thread);
    assert!(cwd.starts_with(&scratch), "{cwd} is not in {scratch}");
    assert_eq!(branch, None);

    drop(runtime);
    tokio.block_on(server.kill());
}
