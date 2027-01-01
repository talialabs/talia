//! Other ways to start a thread: without a project, from a pull request, in an earlier worktree.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime, TextEdit};
use serde_json::json;
use talia_native::app::changes::Scope;
use talia_native::app::{App, Main};
use talia_native::{SIZE, diff_scenes, host_with};
use talia_native_client::attached::{File, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::threads::{Mode, Ref};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, PROJECT, Server as Talia, call};

use crate::issues::scripted_gh;
use crate::server::{now, until};
use crate::threads::{asked, on_a_real_server};
use crate::window::actions;
use crate::{FRAME, enter, scene, scene_in, settle};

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
    let mut all = runtime.elements().into_iter();
    let alert = all.find(|one| one.role == "alert" && !one.exiting);
    assert_eq!(alert.and_then(|one| one.accessible_name), None);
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

/// Presses a button of the question about a project's commands. It comes by itself, when the server
/// has answered: only once it has been there for a while is it pressed.
fn answer(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| element(runtime, key).is_some());
    crate::threads::wait_out_a_double_click(runtime);
    press(runtime, key);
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
    crate::take_the_current(runtime);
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
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "first"]);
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
    until(
        &mut runtime,
        "the list, with the keys in its search",
        |runtime| {
            // The keyed element is the field's frame: the caret is on the input inside it.
            let mut all = runtime.elements().into_iter();
            let keys = all.any(|one| one.caret.is_some() && one.path.contains("ref-search"));
            runtime.find("ref:wick").is_some() && keys
        },
    );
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

/// A ref that a worktree holds is looked up there first. What is chosen before that answer comes
/// counts, and the first pick checks nothing out.
#[test]
fn a_pick_that_was_overtaken_checks_nothing_out() {
    let oil = "/home/keeper/worktrees/oil";
    let held = || Ref {
        name: "feat/oil-level".into(),
        worktree: Some(oil.into()),
        ..Ref::default()
    };
    let other = Ref {
        name: "main".into(),
        ..Ref::default()
    };
    // The list of the pick was older than a checkout made in the worktree.
    let moved = json!({"isRepo": true, "refs": [{"name": "wick", "current": true}]});
    let switches = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "vcs.switchRef" => {
                call.payload["refName"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let overtaken = |then: &dyn Fn(&mut Main)| {
        let mut runtime = scene("start-modes");
        let main = runtime.state.main_mut().expect("the main screen");
        main.pick_ref(held());
        let (number, call) = asked(&runtime, "vcs.listRefs").expect("a look into the worktree");
        assert_eq!(call.payload["cwd"], oil);
        let main = runtime.state.main_mut().expect("the main screen");
        then(main);
        let answer = Ok(moved.clone());
        main.heard(Event::Answered { number, answer });
        switches(&runtime)
    };
    assert_eq!(overtaken(&|main| main.pick_ref(other.clone())), ["main"]);
    let none: [&str; 0] = [];
    assert_eq!(overtaken(&|main| main.choose_mode(Mode::Worktree)), none);
    assert_eq!(overtaken(&|_| {}), ["feat/oil-level"]);

    // The look into the worktree is not asked again, and without its answer nothing is checked out.
    let mut runtime = scene("start-modes");
    let main = runtime.state.main_mut().expect("the main screen");
    main.pick_ref(held());
    let (number, call) = asked(&runtime, "vcs.listRefs").expect("a look into the worktree");
    assert!(!call.asks_again());
    let answer = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    assert_eq!(switches(&runtime), none);
}

/// The one request of the invented host.
fn host_says(name: &str, _: &[(String, serde_json::Value)]) -> Option<serde_json::Value> {
    (name == "PullRequestByNumber").then(|| {
        json!({"data": {"rateLimit": {"cost": 1}, "repository": {"pullRequest": {
            "number": 42, "title": "Trim the wick before dusk",
            "url": "https://github.com/Acme/App/pull/42",
            "baseRefName": "main", "headRefName": "wick-trim",
            "headRefOid": "0123456789abcdef0123456789abcdef01234567",
            "state": "OPEN", "isDraft": false, "mergedAt": null, "closedAt": null,
            "updatedAt": "2026-12-20T09:00:00Z", "isCrossRepository": false,
            "headRepository": {"name": "App", "nameWithOwner": "Acme/App"},
            "headRepositoryOwner": {"__typename": "Organization", "login": "Acme"},
        }}}})
    })
}

/// Opens the new thread's dialog through what is typed over its list of refs.
fn ask_for_request(runtime: &mut Runtime<App>, typed: &str) {
    press(runtime, "branch");
    until(
        runtime,
        "the list, with the keys in its search",
        |runtime| {
            let mut all = runtime.elements().into_iter();
            all.any(|one| one.caret.is_some() && one.path.contains("ref-search"))
        },
    );
    for letter in typed.chars() {
        runtime.key(rune::Key::Text(letter.to_string()).into());
    }
    says(runtime, "checkout-pull", "Checkout pull request 42");
    press(runtime, "checkout-pull");
    until(runtime, "the request", |runtime| {
        runtime.find("pull-found").is_some()
    });
}

#[test]
fn a_thread_starts_from_a_pull_request_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let _host = scripted_gh(&home, host_says);
    let project = home.path().join("project");
    let remote = home.path().join("remote.git");
    let at = remote.display().to_string();
    // `scripted_gh` has made the repository, with whatever this machine names a first branch.
    git(&project, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&project, &["init", "-q", "--bare", "-b", "main", &at]);
    git(&project, &["push", "-q", &at, "main"]);
    git(&project, &["checkout", "-q", "-b", "wick-trim"]);
    git(
        &project,
        &["commit", "-q", "--allow-empty", "-m", "trimmed"],
    );
    let tip = git(&project, &["rev-parse", "HEAD"]);
    let heads = ["wick-trim:wick-trim", "wick-trim:refs/pull/42/head"];
    git(&project, &["push", "-q", &at, heads[0], heads[1]]);
    git(&project, &["checkout", "-q", "main"]);
    git(&project, &["branch", "-q", "-D", "wick-trim"]);
    // `ssh` serves the local repository, so that nothing leaves the machine.
    std::fs::write(
        home.path().join("bin/ssh"),
        format!("#!/bin/sh\nexec git upload-pack '{at}'\n"),
    )
    .expect("a program");
    let (mut runtime, server, _) = on_a_real_server(&tokio, &home);

    // In the project's folder, by its number.
    let thread = new_thread(&mut runtime);
    ask_for_request(&mut runtime, "#42");
    press(&mut runtime, "pull-local");
    says(&mut runtime, "branch", "Branch: wick-trim");
    // The folder's own status can name the branch before the checkout has answered.
    until(&mut runtime, "the dialog to close", |runtime| {
        runtime.find("pull-dialog").is_none()
    });
    assert_eq!(git(&project, &["rev-parse", "HEAD"]), tip);
    let (cwd, branch) = send(&mut runtime, &thread);
    assert_eq!(cwd, project.display().to_string());
    assert_eq!(branch.as_deref(), Some("wick-trim"));
    until(&mut runtime, "the link to the request", |runtime| {
        let row = main_of(runtime).view.shell.thread(&thread);
        row.and_then(|row| row.pull.as_ref())
            .is_some_and(|pull| pull.number == 42)
    });

    // A new worktree is refused while the project's folder has the branch: the server says so.
    let thread = new_thread(&mut runtime);
    ask_for_request(&mut runtime, "42");
    press(&mut runtime, "pull-worktree");
    until(&mut runtime, "why not", |runtime| {
        label(runtime, "pull-dialog-error")
            .is_some_and(|words| words.contains("already checked out in the main repo"))
    });
    press(&mut runtime, "pull-cancel");
    assert!(runtime.find("pull-dialog").is_none());
    git(&project, &["checkout", "-q", "main"]);
    ask_for_request(&mut runtime, "42");
    press(&mut runtime, "pull-worktree");
    says(&mut runtime, "env-mode", "Work in: Current worktree");
    says(&mut runtime, "branch", "Branch: wick-trim");
    let (cwd, branch) = send(&mut runtime, &thread);
    assert_ne!(cwd, project.display().to_string());
    assert_eq!(branch.as_deref(), Some("wick-trim"));
    assert_eq!(git(Path::new(&cwd), &["rev-parse", "HEAD"]), tip);
    assert_eq!(git(&project, &["branch", "--show-current"]), "main");

    drop(runtime);
    tokio.block_on(server.kill());
}

/// Every request of `method` the screen sent, oldest first.
fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, serde_json::Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

/// Answers the newest request of `method`.
fn heard(runtime: &mut Runtime<App>, method: &str, answer: Result<serde_json::Value, Refusal>) {
    let number = sent(runtime, method).last().expect("a request").0;
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

fn refused(words: &str) -> Refusal {
    Refusal {
        tag: String::new(),
        text: words.to_owned(),
    }
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn said(runtime: &Runtime<App>, title: &str) -> usize {
    let notices = runtime
        .state
        .main()
        .expect("the main screen")
        .notices_said();
    notices.iter().filter(|one| one.1 == title).count()
}

/// The dialog that adds a project, on a server that makes new ones and works with GitHub.
fn adding_a_project() -> Runtime<App> {
    let mut runtime = scene("field");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.set_config(&json!({"newProjectsRoot": "/home/keeper/new", "settings": {}}));
            main.open_add_project();
        }
    });
    let github = json!({"sourceControlProviders": [{"kind": "github", "label": "GitHub",
        "status": "available", "installHint": "Install it", "auth": {"status": "authenticated",
        "account": {"_tag": "Some", "value": "keeper"}, "detail": {"_tag": "None"}}}]});
    heard(&mut runtime, "server.discoverSourceControl", Ok(github));
    runtime
}

fn first_project(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    main.view.shell.projects[0].id.clone()
}

#[test]
fn a_new_project_is_made_once_and_published() {
    let mut runtime = adding_a_project();
    press(&mut runtime, "source-new");
    type_in(&mut runtime, "The Lamp Room");
    let summary = label(&runtime, "new-project-summary");
    assert_eq!(
        summary.as_deref(),
        Some("Creates /home/keeper/new/the-lamp-room")
    );
    press(&mut runtime, "new-project-publish-switch");
    press(&mut runtime, "making-go");
    // While it is made there is no second press.
    assert!(element(&runtime, "making-go").expect("it").disabled);
    runtime.click("making-go");
    settle(&mut runtime);
    let made = sent(&runtime, "projects.createNew");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, json!({"name": "The Lamp Room"}));

    let no = refused("A folder of that name has files in it.");
    heard(&mut runtime, "projects.createNew", Err(no));
    assert_eq!(said(&runtime, "Could not create the project"), 1);
    press(&mut runtime, "making-go");
    assert_eq!(sent(&runtime, "projects.createNew").len(), 2);

    let project = first_project(&runtime);
    let root = "/home/keeper/new/the-lamp-room";
    let answer = json!({"projectId": project, "workspaceRoot": root});
    heard(&mut runtime, "projects.createNew", Ok(answer));
    assert!(element(&runtime, "making-dialog").is_none());
    assert_eq!(said(&runtime, "Created The Lamp Room"), 1);
    let published = sent(&runtime, "sourceControl.publishRepository");
    assert_eq!(
        published.last().expect("a publish").1,
        json!({"cwd": root, "provider": "github", "repository": "github.com/keeper/the-lamp-room",
            "visibility": "private"})
    );
    let main = runtime.state.main().expect("the main screen");
    let draft = main.new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, project);
    heard(
        &mut runtime,
        "sourceControl.publishRepository",
        Err(refused("The name is taken.")),
    );
    assert_eq!(said(&runtime, "Could not create the GitHub repository"), 1);
    let words = "The name is taken. keeper/the-lamp-room may have been created";
    assert!(
        runtime
            .elements()
            .into_iter()
            .any(|one| { one.accessible_name.is_some_and(|name| name.contains(words)) })
    );
    // The notice is the one place to publish it again.
    let before = sent(&runtime, "sourceControl.publishRepository").len();
    press(&mut runtime, "action");
    // It looks first: a folder with a remote by now is not published again.
    assert_eq!(
        sent(&runtime, "sourceControl.publishRepository").len(),
        before
    );
    let status = json!({"isRepo": true, "hasPrimaryRemote": false});
    heard(&mut runtime, "vcs.refreshStatus", Ok(status));
    let again = sent(&runtime, "sourceControl.publishRepository");
    assert_eq!(again.len(), before + 1);
    assert_eq!(again[before].1, again[before - 1].1);
}

/// A choice of the host turns the repository on, so an arrow that only passes over one must not.
#[test]
fn a_new_project_goes_to_the_host_that_is_chosen_and_not_to_one_passed_over() {
    for chosen in [false, true] {
        let mut runtime = scene("start-new-project-hosts");
        press(&mut runtime, "new-project-publish-switch");
        runtime.update(|_, tx| tx.focus("publish:github", true));
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::Right));
        settle(&mut runtime);
        assert!(element(&runtime, "publish:gitlab").expect("it").focused);
        if chosen {
            runtime.key(KeyEvent::from(Key::Text(" ".to_owned())));
            settle(&mut runtime);
        }
        press(&mut runtime, "making-go");
        let root = "/home/keeper/projects/lamp-room";
        let made = json!({"projectId": first_project(&runtime), "workspaceRoot": root});
        heard(&mut runtime, "projects.createNew", Ok(made));
        let published = sent(&runtime, "sourceControl.publishRepository");
        let to: Vec<_> = { published.iter() }.map(|one| &one.1["provider"]).collect();
        assert_eq!(to, if chosen { vec!["gitlab"] } else { vec![] });
    }
}

#[test]
fn a_repository_is_looked_up_and_then_cloned() {
    let mut runtime = adding_a_project();
    press(&mut runtime, "source-github");
    type_in(&mut runtime, "acme/");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(said(&runtime, "Repository name incomplete"), 1);
    assert!(sent(&runtime, "sourceControl.lookupRepository").is_empty());

    type_in(&mut runtime, "lamp");
    runtime.key(KeyEvent::from(Key::Enter));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let looked = sent(&runtime, "sourceControl.lookupRepository");
    assert_eq!(looked.len(), 1);
    assert_eq!(
        looked[0].1,
        json!({"provider": "github", "repository": "acme/lamp"})
    );
    let no = Refusal {
        tag: "SourceControlRepositoryError".to_owned(),
        text: json!({"_tag": "SourceControlRepositoryError", "provider": "github",
            "operation": "lookup", "detail": "There is no such repository."})
        .to_string(),
    };
    heard(&mut runtime, "sourceControl.lookupRepository", Err(no));
    assert_eq!(said(&runtime, "Repository lookup failed"), 1);
    let words = runtime
        .state
        .main()
        .expect("the main screen")
        .notices_said();
    assert!(!format!("{words:?}").contains("_tag"), "{words:?}");

    press(&mut runtime, "making-go");
    let found = json!({"provider": "github", "nameWithOwner": "acme/lamp",
        "url": "https://example.com/acme/lamp", "sshUrl": "git@example.com:acme/lamp"});
    heard(&mut runtime, "sourceControl.lookupRepository", Ok(found));
    assert!(element(&runtime, "making-dialog").is_none());
    let main = runtime.state.main().expect("the main screen");
    let adding = main.places.adding.as_ref().expect("the destination");
    assert_eq!(&*adding.input.text, "~/lamp");
    press(&mut runtime, "add-submit");
    let cloned = sent(&runtime, "projectClone.start")
        .pop()
        .expect("a clone")
        .1;
    assert_eq!(cloned["remoteUrl"], "https://example.com/acme/lamp");
    assert_eq!(cloned["destinationPath"], "~/lamp");
}

#[test]
fn the_keys_reach_every_way_to_add_a_project() {
    let mut runtime = adding_a_project();
    // New project, local folder, Git URL, GitHub.
    for _ in 0..3 {
        runtime.key(KeyEvent::from(Key::Down));
    }
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(element(&runtime, "lookup-repository").is_some());
}

#[test]
fn a_new_worktree_takes_the_chosen_repositories_of_a_project_of_several() {
    let mut runtime = scene("start-repositories");
    let chip = |runtime: &Runtime<App>| label(runtime, "repositories").unwrap_or_default();
    assert_eq!(
        chip(&runtime),
        "Repositories in the new worktree: All repositories"
    );
    let api = "repository:/home/keeper/code/lighthouse/api";
    press(&mut runtime, api);
    assert_eq!(
        chip(&runtime),
        "Repositories in the new worktree: 1 repository"
    );
    press(&mut runtime, "repository-none");
    assert_eq!(
        chip(&runtime),
        "Repositories in the new worktree: No repositories"
    );
    press(&mut runtime, "repository-all");
    press(&mut runtime, api);
    press(&mut runtime, "repository-base");
    type_in(&mut runtime, "main");
    press(&mut runtime, "repositories");
    press(&mut runtime, "message");
    type_in(&mut runtime, "Trim the wick");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let none = json!({"commands": []});
    heard(&mut runtime, "workspace.layoutCommands", Ok(none));
    let launches = sent(&runtime, "orchestration.launchThread");
    assert_eq!(
        launches.last().expect("a launch").1["workspaceStrategy"],
        json!({"type": "worktree", "plainProjectBaseRef": "main",
            "repositories": [{"path": "/home/keeper/code/lighthouse/apps/web"}],
            "startFromOrigin": true})
    );
}

/// The server says to the newest question about the session that it has these permissions.
pub(crate) fn permits(runtime: &mut Runtime<App>, permissions: &[&str]) {
    let mut asked = actions(runtime).iter().rev();
    let number = asked.find_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::Own(path),
            ..
        } if path == talia_native_client::usage::SESSION => Some(*number),
        _ => None,
    });
    let number = number.expect("the session was asked for");
    let session = json!({"authenticated": true, "permissions": permissions});
    runtime.update(move |app, _| {
        let file = Ok(File {
            bytes: session.to_string().into_bytes().into(),
            decoded: None,
        });
        let main = app.main_mut().expect("the screen");
        main.heard(Event::Fetched { number, file });
    });
    settle(runtime);
}

/// What a session that works on threads and repositories has.
pub(crate) const ALL_RIGHTS: [&str; 2] = ["orchestration:operate", "source-control:write"];

/// The answer about what this session may do, to the newest request for it.
pub(crate) fn session(runtime: &mut Runtime<App>, scope: &str) {
    let number = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Fetch { number, .. } => Some(*number),
            _ => None,
        });
    let number = number.expect("the session was asked for");
    let session = json!({"authenticated": true, "scopes": [scope]});
    runtime.update(move |app, _| {
        let file = Ok(File {
            bytes: session.to_string().into_bytes().into(),
            decoded: None,
        });
        let main = app.main_mut().expect("the screen");
        main.heard(Event::Fetched { number, file });
    });
    settle(runtime);
}

fn launches(runtime: &Runtime<App>) -> usize {
    sent(runtime, "orchestration.launchThread").len()
}

#[test]
fn a_new_worktree_waits_until_the_project_s_commands_are_approved() {
    const CREATE: &str = "make-trees \"$1\" &&  touch done";
    const APPROVE: &str = "workspace.approveLayoutCommands";
    let commands = || {
        Ok(json!({"commands": [
            {"kind": "create", "command": CREATE, "approved": false},
            {"kind": "remove", "command": "rm-trees", "approved": true},
        ]}))
    };
    let mut runtime = scene("new-thread");
    runtime.click("message");
    enter(&mut runtime, "Trim the wick");
    settle(&mut runtime);
    // Nothing is sent but the question what the project's commands are, and only once.
    assert!(element(&runtime, "send").expect("it").disabled);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime, "workspace.layoutCommands").len(), 1);
    assert_eq!(launches(&runtime), 0);
    heard(&mut runtime, "workspace.layoutCommands", commands());
    session(&mut runtime, "terminal:operate");
    let shown = |runtime: &Runtime<App>, words: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.accessible_name.as_deref() == Some(words))
    };
    assert!(shown(&runtime, CREATE), "the command, as it is written");
    assert!(!shown(&runtime, "rm-trees"), "what is approved already");
    // The Return that sent the message answers nothing, nor does a press that was on its way.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    press(&mut runtime, "layout-approve:1");
    assert!(sent(&runtime, APPROVE).is_empty());
    assert!(element(&runtime, "layout-dialog").is_some());

    // Cancelled: nothing was sent, and the words are still there.
    answer(&mut runtime, "layout-cancel:1");
    assert!(element(&runtime, "layout-dialog").is_none());
    assert_eq!(launches(&runtime), 0);
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.draft_words(), "Trim the wick");

    press(&mut runtime, "send");
    heard(&mut runtime, "workspace.layoutCommands", commands());
    session(&mut runtime, "terminal:operate");
    answer(&mut runtime, "layout-approve:2");
    let approved = sent(&runtime, APPROVE);
    assert_eq!(approved.len(), 1);
    assert_eq!(
        approved[0].1["approvals"],
        json!([{"kind": "create", "command": CREATE}])
    );
    assert_eq!(launches(&runtime), 0, "not before the yes is recorded");
    heard(&mut runtime, APPROVE, Ok(json!({})));
    assert_eq!(launches(&runtime), 1);
}

/// A press beside the card, on the ground behind it.
pub(crate) fn press_beside(runtime: &mut Runtime<App>) {
    runtime.pointer_move(3.0, 3.0);
    runtime.pointer_down(3.0, 3.0);
    runtime.pointer_up(3.0, 3.0);
    settle(runtime);
}

#[test]
fn escape_does_not_take_back_a_question_about_commands_that_has_just_come() {
    let mut runtime = scene("new-thread");
    runtime.click("message");
    enter(&mut runtime, "Trim the wick");
    settle(&mut runtime);
    let commands = json!({"commands": [{"kind": "create", "command": "make-trees"}]});
    heard(&mut runtime, "workspace.layoutCommands", Ok(commands));
    session(&mut runtime, "terminal:operate");
    assert!(element(&runtime, "layout-dialog").is_some());
    // One command is not counted.
    assert!(element(&runtime, "layout-count").is_none());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(element(&runtime, "layout-dialog").is_some());

    crate::threads::wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(element(&runtime, "layout-dialog").is_none());
    assert!(sent(&runtime, "workspace.approveLayoutCommands").is_empty());
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.draft_words(), "Trim the wick");
}

#[test]
fn a_press_beside_a_pull_request_s_dialog_closes_it_only_while_its_field_is_empty() {
    for (name, dialog) in [
        ("start-checkout", "pull-dialog"),
        ("link-pull", "link-pull-dialog"),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        // Also at once, before what is typed has been taken up.
        runtime.key(KeyEvent::from(Key::Text("4".to_owned())));
        press_beside(&mut runtime);
        assert!(element(&runtime, dialog).is_some(), "{name}: it is lost");
        // The press left the field.
        let field = { runtime.elements().into_iter() }
            .find(|one| one.role == "textbox" && one.path.contains(dialog));
        runtime.click(&field.expect("its field").path);
        runtime.key(KeyEvent::from(Key::End));
        for _ in 0..60 {
            runtime.key(KeyEvent::from(Key::Backspace));
        }
        settle(&mut runtime);
        press_beside(&mut runtime);
        assert!(element(&runtime, dialog).is_none(), "{name}: it stays");
    }
}

#[test]
fn a_press_beside_a_new_project_closes_it_only_before_it_has_a_name() {
    let mut runtime = scene("start-new-project");
    let beside = |runtime: &mut Runtime<App>| {
        press_beside(runtime);
        element(runtime, "making-dialog").is_some()
    };
    runtime.key(KeyEvent::from(Key::Text("a".to_owned())));
    settle(&mut runtime);
    assert!(beside(&mut runtime), "what is typed is not lost");
    runtime.click("new-project-name");
    runtime.key(KeyEvent::from(Key::End));
    for _ in 0..40 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    settle(&mut runtime);
    assert!(!beside(&mut runtime));
}

#[test]
fn a_command_that_runs_past_its_box_says_so_outside_it() {
    let runtime = scene("start-commands-long");
    let well = element(&runtime, "layout-command:create").expect("the box");
    let note = element(&runtime, "layout-length:create").expect("how long it is");
    let [_, top, _, height] = note.rect;
    assert!(
        top + height <= well.rect[1],
        "{:?} {:?}",
        note.rect,
        well.rect
    );
    let said = "17 lines. Scroll to read all of them.";
    let mut all = runtime.elements().into_iter();
    assert!(all.any(|one| one.accessible_name.as_deref() == Some(said)));
}

#[test]
fn the_buttons_of_the_dialog_of_commands_stay_in_the_smallest_window() {
    let small = (640.0, 420.0);
    let runtime = scene_in("start-commands-long", small, || talia_native::scenes::NOW);
    for key in ["layout-dialog", "layout-cancel:1", "layout-approve:1"] {
        let [_, y, _, h] = element(&runtime, key).expect(key).rect;
        assert!(y >= 0.0 && y + h <= small.1, "{key}: {y} + {h}");
    }
}

/// "Approve" is for both: the second one is under the edge there.
#[test]
fn a_low_window_says_that_a_second_command_is_approved_too() {
    let runtime = scene_in("start-commands-long", (640.0, 420.0), || {
        talia_native::scenes::NOW
    });
    let inside = element(&runtime, "layout-dialog-body")
        .expect("what scrolls")
        .rect;
    let end = inside[1] + inside[3];
    let second = element(&runtime, "layout-command:remove").expect("the second");
    assert!(second.rect[1] >= end, "{:?} in {inside:?}", second.rect);

    let [_, y, _, h] = element(&runtime, "layout-count").expect("how many").rect;
    assert!(y >= inside[1] && y + h <= end, "{y} + {h} in {inside:?}");
    let said = "2 commands, approved together. Read all of them.";
    let mut all = runtime.elements().into_iter();
    assert!(all.any(|one| one.accessible_name.as_deref() == Some(said)));

    // The bar of the whole, not that of the first command's box.
    let mut all = runtime.elements().into_iter();
    let bar = all.find(|one| {
        one.key.as_deref() == Some("thumb")
            && one
                .path
                .contains("layout-dialog-body-scroll-area/scroll-bar")
    });
    let [_, top, wide, high] = bar.expect("the bar").rect;
    assert!(wide > 0.0 && high > 0.0 && high < inside[3]);
    assert!(top >= inside[1] && top + high <= end);
}

/// The branches of a new thread's folder could not be read: git's words, not the error's JSON.
#[test]
fn a_look_at_the_branches_that_git_refuses_says_why() {
    let mut runtime = scene("new-thread");
    press(&mut runtime, "new-thread");
    crate::take_the_current(&mut runtime);
    let no = Refusal {
        tag: "GitCommandError".to_owned(),
        text: json!({"_tag": "GitCommandError", "operation": "GitVcsDriver.listRefs",
            "command": "git branch", "cwd": "/code/lamps", "detail": "git took too long."})
        .to_string(),
    };
    heard(&mut runtime, "vcs.listRefs", Err(no));
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.notice.as_deref(), Some("git took too long."));
}

#[test]
fn a_second_start_does_not_drop_the_first_one_that_waits() {
    let mut runtime = scene("new-thread");
    let commands = || Ok(json!({"commands": [{"kind": "create", "command": "make-trees"}]}));
    let open = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.thread_id().expect("a new thread").to_owned()
    };
    runtime.click("message");
    enter(&mut runtime, "Trim the wick");
    settle(&mut runtime);
    let first = open(&runtime);
    // Another new thread is written and sent while the first one's commands are being read.
    press(&mut runtime, "new-thread");
    crate::take_the_current(&mut runtime);
    assert_ne!(open(&runtime), first);
    let refs = json!({"isRepo": true, "refs": [{"name": "main", "current": true}]});
    heard(&mut runtime, "vcs.listRefs", Ok(refs));
    runtime.click("message");
    enter(&mut runtime, "Oil the lamp");
    settle(&mut runtime);
    let reads = sent(&runtime, "workspace.layoutCommands");
    assert_eq!(reads.len(), 2);
    for (number, _) in reads {
        runtime.update(|app, _| {
            if let Some(main) = app.main_mut() {
                main.heard(Event::Answered {
                    number,
                    answer: commands(),
                });
            }
        });
        settle(&mut runtime);
        session(&mut runtime, "terminal:operate");
    }

    answer(&mut runtime, "layout-approve:2");
    heard(
        &mut runtime,
        "workspace.approveLayoutCommands",
        Ok(json!({})),
    );
    assert_eq!(launches(&runtime), 1);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread(&first);
        }
    });
    settle(&mut runtime);
    answer(&mut runtime, "layout-approve:1");
    heard(
        &mut runtime,
        "workspace.approveLayoutCommands",
        Ok(json!({})),
    );
    assert_eq!(launches(&runtime), 2);
}

#[test]
fn a_session_that_may_not_approve_is_told_and_starts_nothing() {
    let mut runtime = scene("new-thread");
    runtime.click("message");
    enter(&mut runtime, "Trim the wick");
    settle(&mut runtime);
    let commands = json!({"commands": [{"kind": "create", "command": "make-trees"}]});
    heard(&mut runtime, "workspace.layoutCommands", Ok(commands));
    session(&mut runtime, "orchestration:operate");
    assert!(element(&runtime, "layout-dialog").is_none());
    assert_eq!(launches(&runtime), 0);
    let main = runtime.state.main().expect("the main screen");
    let notice = main.notice.as_deref().unwrap_or_default();
    assert!(notice.contains("cannot approve it"), "{notice}");
    assert_eq!(main.draft_words(), "Trim the wick");
}

#[test]
fn a_key_opens_a_new_thread_without_a_project() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.set_config(&json!({"scratchWorkspaceRoot": "/home/keeper/scratch"}));
        }
    });
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Text("n".into()),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            alt: true,
            ..Mods::default()
        },
    });
    settle(&mut runtime);
    let project = first_project(&runtime);
    heard(
        &mut runtime,
        "projects.ensureScratch",
        Ok(json!({"projectId": project})),
    );
    let main = runtime.state.main().expect("the main screen");
    let draft = main.new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, project);
}

/// The keys leave the field of a name with no press beside it (finding H33).
#[test]
fn the_key_for_a_new_thread_keeps_the_name_that_is_being_typed() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"scratchWorkspaceRoot": "/home/keeper/scratch"}));
        let thread = main.thread_id().expect("a thread").to_owned();
        main.start_title_rename(&thread);
        *main.title_rename_text().expect("the field") = TextEdit::new("Winter lamps".to_owned());
    });
    settle(&mut runtime);
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Text("n".into()),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            alt: true,
            ..Mods::default()
        },
    });
    settle(&mut runtime);
    let (_, sent) = asked(&runtime, "orchestration.dispatchCommand").expect("the new name");
    assert_eq!(sent.payload["title"], "Winter lamps");
}

/// Writes the `t3.json` that has the project's own command make its new worktrees, and returns
/// the command. Every run leaves a line of `mark` beside the project.
fn commands_file(project: &Path, mark: &str) -> String {
    let create = format!(
        "git worktree add -q -b \"$T3_WORKTREE_BRANCH\" \"$T3_WORKTREE_PROJECT_PATH\" \
         \"$T3_WORKTREE_BASE\" && echo {mark} >> ../layout-ran"
    );
    let file = json!({"worktreeLayout": {"create": create}});
    std::fs::write(project.join("t3.json"), file.to_string()).expect("the file");
    create
}

/// A new thread that is to work in a new worktree, its message sent.
fn send_in_a_new_worktree(runtime: &mut Runtime<App>, key: KeyEvent) -> String {
    let thread = new_thread(runtime);
    press(runtime, "env-mode");
    press(runtime, "mode:New worktree");
    until(runtime, "the base branch", |runtime| {
        label(runtime, "base-branch").is_some_and(|words| words.contains("main"))
    });
    runtime.click("message");
    for letter in "Trim the wick".chars() {
        runtime.key(Key::Text(letter.to_string()).into());
    }
    runtime.key(key);
    settle(runtime);
    thread
}

fn started(runtime: &mut Runtime<App>, thread: &str) {
    until(runtime, "the thread in its worktree", |runtime| {
        let row = main_of(runtime).view.shell.thread(thread);
        row.is_some_and(|row| row.worktree)
    });
}

#[test]
fn a_project_s_commands_run_only_after_a_yes_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let project = home.path().join("project");
    let ran = home.path().join("layout-ran");
    let ran = || std::fs::read_to_string(&ran).unwrap_or_default();
    let worktrees = || git(&project, &["worktree", "list"]).lines().count();
    git(&project, &["init", "-q", "-b", "main"]);
    let create = commands_file(&project, "one");
    git(&project, &["add", "t3.json"]);
    git(&project, &["commit", "-q", "-m", "first"]);
    let (mut runtime, server, _) = on_a_real_server(&tokio, &home);
    let shows = |runtime: &Runtime<App>, words: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.accessible_name.as_deref() == Some(words))
    };

    // The question shows the command as the file has it, and Cancel sends nothing.
    let first = send_in_a_new_worktree(&mut runtime, Key::Enter.into());
    until(&mut runtime, "the question", |runtime| {
        element(runtime, "layout-dialog").is_some()
    });
    assert!(shows(&runtime, &create));
    answer(&mut runtime, "layout-cancel:1");
    assert!(element(&runtime, "layout-dialog").is_none());
    assert_eq!(main_of(&runtime).draft_words(), "Trim the wick");
    assert!(main_of(&runtime).view.shell.thread(&first).is_none());
    assert_eq!((ran(), worktrees()), (String::new(), 1));

    // Sent again, it is asked again; after the yes the command makes the worktree.
    press(&mut runtime, "send");
    answer(&mut runtime, "layout-approve:2");
    started(&mut runtime, &first);
    assert_eq!((ran().as_str(), worktrees()), ("one\n", 2));

    // What is approved is not asked about again.
    let second = send_in_a_new_worktree(&mut runtime, Key::Enter.into());
    started(&mut runtime, &second);
    assert_eq!((ran().as_str(), worktrees()), ("one\none\n", 3));

    // Another command is, also when the message was sent in the background.
    let create = commands_file(&project, "two");
    let mac = cfg!(target_os = "macos");
    let background = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            alt: true,
            ..Mods::default()
        },
    };
    let third = send_in_a_new_worktree(&mut runtime, background);
    until(&mut runtime, "the question", |runtime| {
        element(runtime, "layout-dialog").is_some()
    });
    assert!(shows(&runtime, &create));
    assert_eq!(worktrees(), 3);
    // Each send that reads the commands has its own number, also one that had nothing to ask.
    answer(&mut runtime, "layout-approve:4");
    started(&mut runtime, &third);
    assert_eq!((ran().as_str(), worktrees()), ("one\none\ntwo\n", 4));
    assert_ne!(main_of(&runtime).thread_id(), Some(third.as_str()));
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A folder that is no repository itself, with two in it, as a project of both.
fn project_of_several(home: &Home) -> Vec<serde_json::Value> {
    let folder = home.path().join("project");
    ["api", "web"]
        .map(|name| {
            let repository = folder.join(name);
            std::fs::create_dir_all(&repository).expect("a repository's folder");
            git(&repository, &["init", "--quiet", "--initial-branch=main"]);
            std::fs::write(repository.join("lamp.txt"), "off\n").expect("a file");
            git(&repository, &["add", "-A"]);
            git(&repository, &["commit", "--quiet", "--message=start"]);
            json!({"path": repository.display().to_string(), "name": name})
        })
        .into()
}

/// The draft is back from the copy on this computer before the server has answered, so what it
/// says of the folder can only be asked later.
#[test]
fn a_new_thread_of_several_repositories_has_its_chooser_after_a_restart() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let tracked = project_of_several(&home);
    let (server, session) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        let project = json!({
            "type": "project.create", "commandId": "command-project",
            "projectId": PROJECT, "title": "Lighthouse",
            "workspaceRoot": home.path().join("project").display().to_string(),
            "trackedFolders": tracked,
        });
        call(&session, "projects.mutate", &project).await;
        (server, session)
    });
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("a session");
    let start = || {
        let host = host_with(store.clone(), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime
    };
    let mut runtime = start();
    until(&mut runtime, "the project", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.view.shell.projects.is_empty())
    });
    new_thread(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("main").choose_mode(Mode::Worktree));
    until(&mut runtime, "the chooser", |runtime| {
        element(runtime, "repositories").is_some()
    });
    runtime.click("message");
    type_in(&mut runtime, "Trim the wick");
    runtime.request_quit(rune::QuitReason::User);
    drop(runtime);
    let port = server.port();
    tokio.block_on(server.kill());

    let mut runtime = start();
    until(&mut runtime, "the draft", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            main.new_draft().is_some() && matches!(main.view.connection, Connection::Waiting { .. })
        })
    });
    let _server = tokio.block_on(Talia::start(&home, port));
    until(&mut runtime, "the chooser again", |runtime| {
        element(runtime, "repositories").is_some()
    });
    assert_eq!(
        label(&runtime, "repositories").as_deref(),
        Some("Repositories in the new worktree: All repositories")
    );
    until(&mut runtime, "what to run it with", |runtime| {
        let main = main_of(runtime);
        main.selection().is_some_and(|one| !one.model.is_empty())
    });
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the thread", |runtime| {
        main_of(runtime).new_draft().is_none()
    });
}

/// The view as the server has it now: whether it is reached, and which projects keep folders.
fn view_is(runtime: &mut Runtime<App>, reached: bool, tracked: &[bool]) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        view.connection = if reached {
            Connection::Connected { failures: 0 }
        } else {
            Connection::Waiting {
                failures: 1,
                reason: "It did not answer".into(),
            }
        };
        let mut shell = (*view.shell).clone();
        for (project, tracks) in shell.projects.iter_mut().zip(tracked) {
            Arc::make_mut(project).tracks_folders = *tracks;
        }
        view.shell = Arc::new(shell);
        main.show_at_once(view);
    });
    settle(runtime);
}

/// Of two new threads side by side, what is said of the folder of one leaves the open "Work in" of
/// the other alone.
#[test]
fn an_answer_for_one_new_thread_leaves_the_open_list_of_another() {
    const REFS: &str = "vcs.listRefs";
    let mut runtime = scene("tools");
    let ids: Vec<String> = {
        let projects = &main_of(&runtime).view.shell.projects;
        projects.iter().map(|one| one.id.clone()).collect()
    };
    let begin = |runtime: &mut Runtime<App>, project: &str| {
        runtime.update(|app, _| app.main_mut().expect("main").new_thread_in(project));
        settle(runtime);
        sent(runtime, REFS).last().expect("asked").0
    };
    let answer = |runtime: &mut Runtime<App>, number: u64, is_repo: bool| {
        let answer = Ok(json!({"isRepo": is_repo, "refs": []}));
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            main.heard(Event::Answered { number, answer });
        });
        settle(runtime);
    };
    let left = begin(&mut runtime, &ids[0]);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_beside("t3", talia_native_client::tabs::Direction::Right);
    });
    settle(&mut runtime);
    let right = begin(&mut runtime, &ids[1]);
    assert_ne!(left, right);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    answer(&mut runtime, right, true);
    // Both panes have the button: the list is opened in the one with the keyboard.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_draft_menu(talia_native::app::threads::Menu::Mode);
    });
    settle(&mut runtime);
    let open = |runtime: &Runtime<App>| element(runtime, "mode:New worktree").is_some();
    assert!(open(&runtime));
    // And only there: the other has no list, and its button does not say that it has one.
    let count = |runtime: &Runtime<App>, is: &dyn Fn(&rune::ElementInfo) -> bool| {
        let shown = runtime.elements();
        shown.iter().filter(|one| !one.exiting && is(one)).count()
    };
    let is = |one: &rune::ElementInfo, key: &str| one.key.as_deref() == Some(key);
    assert_eq!(count(&runtime, &|one| is(one, "env-mode")), 2);
    assert_eq!(count(&runtime, &|one| is(one, "draft-menu")), 1);
    let said = |one: &rune::ElementInfo| is(one, "env-mode") && one.expanded == Some(true);
    assert_eq!(count(&runtime, &said), 1);
    answer(&mut runtime, left, false);
    assert!(open(&runtime));
}

#[test]
fn what_a_new_thread_asks_of_its_folder_is_asked_when_the_server_can_answer() {
    const FOLDERS: &str = "workspace.listFolders";
    const REFS: &str = "vcs.listRefs";
    let asked = |runtime: &Runtime<App>| (sent(runtime, REFS).len(), sent(runtime, FOLDERS).len());
    let mut runtime = scene("new-thread");
    let (refs, folders) = asked(&runtime);
    let ids: Vec<String> = {
        let projects = &main_of(&runtime).view.shell.projects;
        projects.iter().map(|one| one.id.clone()).collect()
    };

    // The list kept on this computer, before the server is reached: nothing is asked, also not of
    // a second new thread.
    view_is(&mut runtime, false, &[true, true]);
    runtime.update(|app, _| app.main_mut().expect("main").new_thread_in(&ids[1]));
    settle(&mut runtime);
    assert_eq!(asked(&runtime), (refs, folders));
    main_of(&runtime);

    // Both are asked about once it is, and not again however often the list is heard.
    view_is(&mut runtime, true, &[true, true]);
    assert_eq!(asked(&runtime), (refs + 2, folders + 2));
    view_is(&mut runtime, true, &[true, true]);
    assert_eq!(asked(&runtime), (refs + 2, folders + 2));

    // The project loses its folders, and gets them again.
    runtime.update(|app, _| app.main_mut().expect("main").choose_mode(Mode::Worktree));
    view_is(&mut runtime, true, &[true, false]);
    assert_eq!(asked(&runtime).1, folders + 2);
    view_is(&mut runtime, true, &[true, true]);
    assert_eq!(asked(&runtime).1, folders + 3);

    // A read that failed is asked again after a reconnect, and not before.
    let refused = Refusal {
        tag: NOT_REACHED.into(),
        text: "The connection was lost.".into(),
    };
    heard(&mut runtime, FOLDERS, Err(refused));
    view_is(&mut runtime, true, &[true, true]);
    assert_eq!(asked(&runtime).1, folders + 3);
    view_is(&mut runtime, false, &[true, true]);
    view_is(&mut runtime, true, &[true, true]);
    assert_eq!(asked(&runtime).1, folders + 5);

    // Return before the answers: no base is named and the server decides, as in the web app.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_config(&json!({
            "scratchWorkspaceRoot": "/home/keeper/scratch",
            "settings": {},
            "environment": {"capabilities": {"worktreeLaunchWithoutBaseRef": true}},
        }));
    });
    runtime.click("message");
    type_in(&mut runtime, "Trim the wick");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    heard(
        &mut runtime,
        "workspace.layoutCommands",
        Ok(json!({"commands": []})),
    );
    let launches = sent(&runtime, "orchestration.launchThread");
    let strategy = &launches.last().expect("a launch").1["workspaceStrategy"];
    assert_eq!(strategy["type"], "worktree", "{strategy}");
    assert_eq!(strategy.get("baseRef"), None, "{strategy}");
}

/// The folder of threads without a project that an import left where it was is an ordinary project
/// for the server, and a repository can lie in it.
#[test]
fn a_new_thread_without_a_project_gets_no_worktree_also_in_an_imported_folder() {
    for root in ["/home/keeper/.talia/scratch", "/home/keeper/.t3/scratch"] {
        let mut runtime = scene("new-thread");
        let id = first_project(&runtime);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            let mut view = main.view.clone();
            let mut shell = (*view.shell).clone();
            for project in shell.projects.iter_mut().filter(|one| one.id == id) {
                let project = Arc::make_mut(project);
                project.workspace_root = root.into();
                project.tracks_folders = true;
            }
            view.shell = Arc::new(shell);
            main.show_at_once(view);
            main.set_config(&json!({
                "scratchWorkspaceRoot": "/home/keeper/.talia/scratch",
                "settings": {"defaultThreadEnvMode": "worktree"},
                "environment": {"capabilities": {"worktreeLaunchWithoutBaseRef": true}},
            }));
            main.new_thread_in(&id);
        });
        settle(&mut runtime);
        // Also before the server has said what the folder is.
        assert_eq!(
            main_of(&runtime).new_draft().unwrap().mode(),
            Mode::Checkout
        );
        heard(
            &mut runtime,
            "vcs.listRefs",
            Ok(json!({"isRepo": false, "refs": []})),
        );
        assert!(element(&runtime, "env-mode").is_none(), "{root}");
        assert!(element(&runtime, "repositories").is_none(), "{root}");

        runtime.click("message");
        type_in(&mut runtime, "Trim the wick");
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        let launches = sent(&runtime, "orchestration.launchThread");
        let strategy = &launches.last().expect("a launch").1["workspaceStrategy"];
        assert_eq!(strategy["type"], "root", "{root}: {strategy}");
    }
}

/// The lines of the open list of refs that stand out: the one Return takes.
fn lit(runtime: &Runtime<App>) -> Vec<String> {
    let lines = runtime.elements().into_iter().filter(|one| !one.exiting);
    let lines = lines.filter(|one| one.fill.a > 0.0);
    lines
        .filter_map(|one| one.key)
        .filter(|key| {
            let prefixes = ["ref:", "pull:", "checkout-pull", "create-ref"];
            prefixes.iter().any(|prefix| key.starts_with(prefix))
        })
        .collect()
}

#[test]
fn a_session_without_the_right_to_write_gets_no_checkout_from_the_new_threads_list() {
    let mut runtime = open_search();
    assert!(element(&runtime, "pull:42").is_some());
    permits(&mut runtime, &["orchestration:operate"]);
    assert!(element(&runtime, "pull:42").is_none());
    assert!(element(&runtime, "ref:main").expect("listed").disabled);
    type_in(&mut runtime, "#42");
    assert!(element(&runtime, "checkout-pull").is_none());
    hit(&mut runtime, Key::Escape);

    let mut runtime = open_search();
    permits(&mut runtime, &["orchestration:operate"]);
    type_in(&mut runtime, "mai");
    hit(&mut runtime, Key::Enter);
    let none: [&str; 0] = [];
    assert_eq!(switched(&runtime), none);
    type_in(&mut runtime, "n-lamp");
    let none_found = json!({"isRepo": true, "refs": []});
    heard(&mut runtime, "vcs.listRefs", Ok(none_found));
    assert!(element(&runtime, "create-ref").is_none());
    hit(&mut runtime, Key::Enter);
    assert!(sent(&runtime, "vcs.createRef").is_empty());
}

/// The open list of refs with its requests, and the keys in its search.
fn open_search() -> Runtime<App> {
    let mut runtime = scene("start-pulls");
    press(&mut runtime, "ref-search");
    runtime
}

fn hit(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn switched(runtime: &Runtime<App>) -> Vec<String> {
    let calls = sent(runtime, "vcs.switchRef").into_iter();
    calls
        .filter_map(|(_, payload)| payload["refName"].as_str().map(str::to_owned))
        .collect()
}

/// `BranchPicker` with `autoHighlight`: the chosen ref is lit at first and the first match after
/// typing, the arrows move and go round, Return takes and Escape closes.
#[test]
fn the_search_of_refs_takes_the_arrows_return_and_escape() {
    let chosen = "ref:feat/fog-signal";
    let mut runtime = open_search();
    assert_eq!(lit(&runtime), [chosen]);
    for next in ["ref:main", "pull:42", "pull:38", chosen] {
        hit(&mut runtime, Key::Down);
        assert_eq!(lit(&runtime), [next]);
    }
    hit(&mut runtime, Key::Up);
    assert_eq!(lit(&runtime), ["pull:38"]);
    hit(&mut runtime, Key::Escape);
    assert!(element(&runtime, "ref-search").is_none());

    // The page of before the words offers nothing they do not name, answered or not.
    let mut runtime = open_search();
    type_in(&mut runtime, "mai");
    assert_eq!(lit(&runtime), ["ref:main"]);
    hit(&mut runtime, Key::Enter);
    assert_eq!(switched(&runtime), ["main"]);
    assert!(element(&runtime, "ref-search").is_none());

    // Typing takes the light back to the first; with the words gone it is on the chosen ref.
    let mut runtime = open_search();
    hit(&mut runtime, Key::Down);
    type_in(&mut runtime, "a");
    assert_eq!(lit(&runtime), [chosen]);
    hit(&mut runtime, Key::Backspace);
    assert_eq!(lit(&runtime), [chosen]);

    // Nothing of that name: the new ref is the only line once the server has said so.
    let mut runtime = open_search();
    type_in(&mut runtime, "lamp-new");
    hit(&mut runtime, Key::Enter);
    assert!(element(&runtime, "ref-search").is_some());
    heard(
        &mut runtime,
        "vcs.listRefs",
        Ok(json!({"isRepo": true, "refs": []})),
    );
    assert_eq!(lit(&runtime), ["create-ref"]);
    hit(&mut runtime, Key::Enter);
    let made = sent(&runtime, "vcs.createRef");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1["refName"], "lamp-new");

    // A request is taken too.
    let mut runtime = open_search();
    type_in(&mut runtime, "bell");
    assert_eq!(lit(&runtime), ["pull:38"]);
    hit(&mut runtime, Key::Enter);
    until(&mut runtime, "the dialog of the request", |runtime| {
        element(runtime, "pull-reference").is_some()
    });
}

/// Rights can be taken away between the start of a thread and the link that follows it.
#[test]
fn a_request_that_may_not_be_linked_says_why() {
    let mut runtime = scene("start-modes");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_checkout("#42");
    settle(&mut runtime);
    let url = "https://github.com/keeper/lamp/pull/42";
    let found = json!({"pullRequest": {"number": 42, "title": "Trim the wick", "url": url,
        "baseBranch": "main", "headBranch": "wick-trim", "state": "open"}});
    heard(&mut runtime, "git.resolvePullRequest", Ok(found.clone()));
    let main = runtime.state.main_mut().expect("the main screen");
    main.confirm_checkout(false);
    settle(&mut runtime);
    let prepared = json!({"pullRequest": found["pullRequest"], "branch": "wick-trim",
        "worktreePath": null, "isOnPullRequestHead": true});
    heard(&mut runtime, "git.preparePullRequestThread", Ok(prepared));
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    settle(&mut runtime);
    heard(&mut runtime, "orchestration.launchThread", Ok(json!({})));
    let why = "The authenticated token is missing required scope: orchestration:operate.";
    let link = sent(&runtime, "orchestration.dispatchCommand");
    let link = link.last().expect("the link");
    assert_eq!(link.1["type"], "thread.pull-request.link");
    let answer = Err(Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: why.to_owned(),
    });
    heard(&mut runtime, "orchestration.dispatchCommand", answer);
    assert_eq!(said(&runtime, "Could not link the pull request"), 1);
}

const PREVIEW: &str = "review.getDiffPreview";

/// The New tab menu of the side panel offers Diff, or does not.
fn offers_diff(runtime: &mut Runtime<App>) -> bool {
    crate::beside::new_tab(runtime);
    settle(runtime);
    runtime.find("open:d").is_some()
}

fn folder_of_draft(runtime: &Runtime<App>) -> String {
    let draft = main_of(runtime).new_draft().expect("a new thread");
    draft.folder().to_owned()
}

/// The server says that the folder is a repository, and then lists what changed in it.
fn repository_listed(runtime: &mut Runtime<App>, folder: &str) {
    runtime.update(|app, _| diff_scenes::status(app.main_mut().expect("main"), folder));
    settle(runtime);
    let payload = sent(runtime, PREVIEW).pop().expect("the changes").1;
    // A new thread has no base of its own: the server picks it.
    let wanted = json!({"cwd": folder, "ignoreWhitespace": true, "metadataOnly": true,
        "sourceKind": "branch-range"});
    assert_eq!(payload, wanted);
    assert!(crate::pulls::says(runtime, "Loading changes..."));
    heard(runtime, PREVIEW, Ok(diff_scenes::listed()));
    assert_eq!(main_of(runtime).diff_files().len(), 3);
}

#[test]
fn a_new_threads_diff_asks_for_the_changes_of_its_checkout() {
    let mut runtime = scene("new-thread");
    let folder = folder_of_draft(&runtime);
    assert!(offers_diff(&mut runtime));
    // Turns were looked at last: a new thread has none, and shows its branch.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.choose_scope(Scope::Turn(None));
    });
    runtime.click("open:d");
    settle(&mut runtime);
    repository_listed(&mut runtime, &folder);

    // Another project: its checkout is read.
    let other = {
        let main = main_of(&runtime);
        let own = &main.thread_row().expect("its row").project_id;
        let mut projects = main.view.shell.projects.iter();
        let other = projects.find(|one| one.id != *own).expect("a second");
        other.id.clone()
    };
    runtime.update(|app, _| app.main_mut().expect("main").choose_project(&other));
    settle(&mut runtime);
    let moved = folder_of_draft(&runtime);
    assert_ne!(moved, folder);
    assert!(runtime.find("open:d").is_none());
    if main_of(&runtime).diff_files().is_empty() {
        repository_listed(&mut runtime, &moved);
    } else {
        panic!("the files of the project it left are still shown");
    }

    // The worktree of an earlier thread: that folder is read.
    let worktree = "/home/keeper/code/oil-worktree";
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut shell = (*main.view.shell).clone();
        let project = shell.projects.iter().find(|one| one.id == other);
        let root = project.expect("it").workspace_root.clone();
        let row = Arc::make_mut(shell.threads.first_mut().expect("a thread"));
        row.project_id.clone_from(&other);
        row.root = root;
        row.cwd = worktree.to_owned();
        row.worktree = true;
        row.marks.updated = "2026-12-21T12:00:00.000Z".into();
        main.view.shell = Arc::new(shell);
        main.use_previous_worktree();
    });
    settle(&mut runtime);
    assert_eq!(folder_of_draft(&runtime), worktree);
    repository_listed(&mut runtime, worktree);
}

#[test]
fn a_new_thread_outside_a_repository_is_told_so_and_offered_no_diff() {
    let mut runtime = scene("new-thread");
    let own = main_of(&runtime)
        .thread_row()
        .expect("its row")
        .project_id
        .clone();
    let mut projects = main_of(&runtime).view.shell.projects.iter();
    let other = projects.find(|one| one.id != own).expect("a second");
    let other = other.id.clone();
    runtime.update(|app, _| app.main_mut().expect("main").choose_project(&other));
    settle(&mut runtime);
    heard(
        &mut runtime,
        "vcs.listRefs",
        Ok(json!({"isRepo": false, "refs": []})),
    );
    assert!(!offers_diff(&mut runtime));
    // The key opens it all the same.
    runtime.update(|app, _| app.main_mut().expect("main").open_diff());
    settle(&mut runtime);
    assert!(crate::pulls::says(&runtime, "Not a git repository"));
}

#[test]
fn a_new_threads_diff_lists_the_changes_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let project = home.path().join("project");
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&project, &["switch", "-q", "-c", "lamp"]);
    std::fs::write(project.join("lamp.txt"), "trim the wick\n").expect("a file");
    git(&project, &["add", "lamp.txt"]);
    git(&project, &["commit", "-q", "-m", "lamp"]);
    let (mut runtime, server, _session) = on_a_real_server(&tokio, &home);
    new_thread(&mut runtime);
    until(&mut runtime, "Diff on offer", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.new_draft().is_some_and(|one| one.refs.is_some()))
    });
    assert!(offers_diff(&mut runtime));
    runtime.click("open:d");
    let lists = |name: &'static str| {
        move |runtime: &Runtime<App>| {
            runtime.state.main().is_some_and(|main| {
                let mut files = main.diff_files().iter();
                files.any(|file| file.entry.path == name)
            })
        }
    };
    until(&mut runtime, "the changed file", lists("lamp.txt"));
    // Sent, its changes are followed as any thread's are.
    let thread = main_of(&runtime).thread_id().expect("it").to_owned();
    // The launcher put the tab over the conversation.
    crate::beside::open_conversation(&mut runtime);
    send(&mut runtime, &thread);
    let tab = crate::beside::tab(&runtime, "diff").expect("the tab");
    runtime.click(&tab);
    settle(&mut runtime);
    std::fs::write(project.join("oil.txt"), "fill the oil\n").expect("a file");
    git(&project, &["add", "oil.txt"]);
    git(&project, &["commit", "-q", "-m", "oil"]);
    until(&mut runtime, "the later file", lists("oil.txt"));
    drop(runtime);
    tokio.block_on(server.kill());
}

/// "No project" stands on the New tab page where the server has the folder for it.
#[test]
fn the_new_tab_page_offers_a_thread_without_a_project() {
    let mut runtime = scene("tools");
    // A side with no thread in it yet: a new tab of a thread offers that thread's own.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.new_pane(talia_native_client::tabs::Direction::Right);
    });
    settle(&mut runtime);
    assert!(runtime.find("new-tab-list").is_some());
    assert!(runtime.find("start-none").is_none());
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.set_config(&json!({"scratchWorkspaceRoot": "/home/keeper/scratch"}));
        }
    });
    settle(&mut runtime);
    runtime.click("start-none");
    settle(&mut runtime);
    let project = first_project(&runtime);
    heard(
        &mut runtime,
        "projects.ensureScratch",
        Ok(json!({"projectId": project})),
    );
    let main = runtime.state.main().expect("the main screen");
    let draft = main.new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, project);
}
