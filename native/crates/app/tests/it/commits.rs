//! Commit, push, pull requests and opening things in an editor.

use std::cell::Cell;
use std::path::Path;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Event, News, Refusal, Store};
use talia_native_testing::Home;

use crate::server::{now, until};
use crate::{FRAME, enter, scene, settle};

fn actions(runtime: &Runtime<App>) -> &[Action] {
    match &runtime.state.main().expect("the main screen").server {
        Server::Scripted(actions) => actions,
        Server::Live(_) => panic!("a scene has no server"),
    }
}

/// The number and the payload of the last action of the git that was started.
pub(crate) fn started(runtime: &Runtime<App>) -> (u64, Value) {
    let found = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "git.runStackedAction" => {
                Some((*number, follow.payload.clone()))
            }
            _ => None,
        });
    found.expect("an action of git")
}

pub(crate) fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.label.as_deref() == Some(words) || one.text.as_deref() == Some(words))
}

pub(crate) fn hear(runtime: &mut Runtime<App>, number: u64, news: News) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Streamed { number, news });
    });
    settle(runtime);
}

/// The server says what the checkout is like now.
pub(crate) fn status(runtime: &mut Runtime<App>, event: Value) {
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").heard_git(&event);
    });
    settle(runtime);
}

pub(crate) fn on_main(changes: bool, ahead: u64) -> Value {
    let files = if changes {
        json!([{"path": "a.rs", "insertions": 1, "deletions": 0}])
    } else {
        json!([])
    };
    json!({"_tag": "snapshot",
        "local": {"isRepo": true, "refName": "main", "isDefaultRef": true,
            "hasPrimaryRemote": true, "hasWorkingTreeChanges": changes,
            "workingTree": {"files": files}},
        "remote": {"hasUpstream": true, "aheadCount": ahead, "behindCount": 0}})
}

#[test]
fn a_folder_has_the_buttons_of_git_only_once_it_is_known_to_be_a_repository() {
    assert!(scene("tools").find("git-options").is_none());
    let mut runtime = scene("git");
    assert!(runtime.find("git-options").is_some());
    // Making a repository waits until the server has said which folder is the shared one.
    runtime.update(|app, _| {
        let config = json!({"scratchWorkspaceRoot": "/home/keeper/scratch", "settings": {}});
        app.main_mut().expect("the main screen").set_config(&config);
    });
    status(
        &mut runtime,
        json!({"_tag": "localUpdated", "local": {"isRepo": false}}),
    );
    assert!(runtime.find("git-options").is_none());
    click(&mut runtime, "git-init");
    let asked = actions(&runtime).iter().any(|action| {
        matches!(action, Action::Call { call, .. }
            if call.method == "vcs.init" && call.payload["cwd"] == "/work/lighthouse")
    });
    assert!(asked);
}

/// Where the button is drawn in the tree. There is one of it, or none.
fn drawn_at(runtime: &Runtime<App>, button: &str) -> String {
    let elements = runtime.elements().into_iter();
    let paths = elements
        .filter(|one| one.path.ends_with(button))
        .map(|one| one.path);
    let paths: Vec<String> = paths.collect();
    assert_eq!(paths.len(), 1, "{button}: {paths:?}");
    paths.into_iter().next().unwrap_or_default()
}

/// The branch of a thread may be known only once the folder's changes are read, which can be after
/// the two buttons of git are drawn. A press is held on one of them while that happens: the button
/// stays where it is in the tree, and the press is its own.
fn press_while_the_branch_arrives(button: &str) -> (Runtime<App>, String) {
    let mut runtime = scene("git");
    // A commit to push, on a branch that the thread has no record of.
    status(
        &mut runtime,
        json!({"_tag": "snapshot",
            "local": {"isRepo": true, "refName": "feat/fog-signal", "isDefaultRef": false,
                "hasPrimaryRemote": true, "hasWorkingTreeChanges": false,
                "workingTree": {"files": []}},
            "remote": {"hasUpstream": true, "aheadCount": 1, "behindCount": 0}}),
    );
    let mut read = None;
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in &mut shell.threads {
            std::sync::Arc::make_mut(row).branch = None;
        }
        main.view.shell = std::sync::Arc::new(shell);
        read = main.view.changes.take();
    });
    settle(&mut runtime);
    assert_eq!(runtime.state.main().and_then(|main| main.branch()), None);
    let before = drawn_at(&runtime, button);
    let (x, y) = runtime.find(button).expect("the button");
    runtime.pointer_down(x, y);
    settle(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").view.changes = read;
    });
    settle(&mut runtime);
    let branch = runtime.state.main().and_then(|main| main.branch());
    assert_eq!(branch, Some("feat/fog-signal"));
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    (runtime, before)
}

#[test]
fn a_press_on_the_push_button_is_heard_though_the_branch_arrives_under_it() {
    let (runtime, before) = press_while_the_branch_arrives("git-push-button");
    let all = actions(&runtime).iter();
    let pushed = all.filter(|action| {
        matches!(action, Action::Follow { follow, .. } if follow.method == "git.runStackedAction")
    });
    assert_eq!(pushed.count(), 1);
    assert_eq!(drawn_at(&runtime, "git-push-button"), before);
}

#[test]
fn a_press_on_the_options_of_git_is_heard_though_the_branch_arrives_under_it() {
    let (runtime, before) = press_while_the_branch_arrives("git-options");
    // Opening the list asks for a fresh status: heard once, and the list stands open.
    let all = actions(&runtime).iter();
    let asked = all.filter(
        |action| matches!(action, Action::Call { call, .. } if call.method == "vcs.refreshStatus"),
    );
    assert_eq!(asked.count(), 1);
    assert!(runtime.find("git-menu").is_some());
    assert_eq!(drawn_at(&runtime, "git-options"), before);
}

fn asked_to_initialize(runtime: &Runtime<App>) -> bool {
    let mut all = actions(runtime).iter();
    all.any(|action| matches!(action, Action::Call { call, .. } if call.method == "vcs.init"))
}

/// Asks to initialize as a press would, whatever is drawn.
fn initialize_unseen(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").init_git();
    });
    settle(runtime);
}

#[test]
fn a_thread_without_a_project_is_never_offered_a_history() {
    let mut runtime = scene("details-no-history-no-project");
    assert!(runtime.find("git-init").is_none());
    assert!(!says(&runtime, "Git actions"));
    initialize_unseen(&mut runtime);
    assert!(!asked_to_initialize(&runtime));

    // The same folder in a project is offered one, and has no changes against a base to show.
    let mut runtime = scene("details-no-history");
    assert!(runtime.find("changes").is_none());
    click(&mut runtime, "git-init");
    assert!(asked_to_initialize(&runtime));
}

#[test]
fn a_project_of_several_repositories_is_not_offered_a_history() {
    let mut runtime = scene("details-no-history");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for project in &mut shell.projects {
            std::sync::Arc::make_mut(project).tracks_folders = true;
        }
        main.view.shell = std::sync::Arc::new(shell);
    });
    settle(&mut runtime);
    assert!(runtime.find("git-init").is_none());
    assert!(!says(&runtime, "Git actions"));
    initialize_unseen(&mut runtime);
    assert!(!asked_to_initialize(&runtime));
}

#[test]
fn a_worktree_is_offered_a_history_only_once_it_is_known_to_be_no_task_folder() {
    for (folder, offered) in [
        (Value::Null, true),
        (
            json!({"root": "/task", "projectRoot": "/work", "projectIsWorktree": false,
                "repositories": []}),
            false,
        ),
    ] {
        let mut runtime = scene("details-no-history");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let mut shell = (*view.shell).clone();
            for row in &mut shell.threads {
                std::sync::Arc::make_mut(row).worktree = true;
            }
            view.shell = std::sync::Arc::new(shell);
            main.show_at_once(view);
        });
        settle(&mut runtime);
        let asked = actions(&runtime)
            .iter()
            .rev()
            .find_map(|action| match action {
                Action::Call { number, call } if call.method == "workspace.taskFolder" => {
                    Some(*number)
                }
                _ => None,
            });
        assert!(runtime.find("git-init").is_none(), "before the answer");
        initialize_unseen(&mut runtime);
        assert!(!asked_to_initialize(&runtime));

        let number = asked.expect("which folder it is was asked");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let answer = Ok(json!({ "taskFolder": folder }));
            main.heard(Event::Answered { number, answer });
        });
        settle(&mut runtime);
        assert_eq!(runtime.find("git-init").is_some(), offered);
        initialize_unseen(&mut runtime);
        assert_eq!(asked_to_initialize(&runtime), offered);
    }
}

#[test]
fn the_list_says_what_can_be_done() {
    let mut runtime = scene("git-menu");
    for row in [
        "git-commit",
        "git-commit-push",
        "git-push",
        "git-pull",
        "git-create",
        "git-sync",
    ] {
        assert!(runtime.find(row).is_some(), "no {row}");
    }
    assert!(says(&runtime, "2 files"));
    // Nothing to push: the row is there and does nothing.
    let before = actions(&runtime).len();
    runtime.click("git-push");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), before);
}

#[test]
fn a_commit_takes_the_message_and_the_chosen_files() {
    let mut runtime = scene("git-menu");
    click(&mut runtime, "git-commit");
    assert!(says(&runtime, "2 of 2 files"));
    click(&mut runtime, "file:docs/signal.md/include");
    assert!(says(&runtime, "1 of 2 files") && says(&runtime, "1 excluded"));
    click(&mut runtime, "commit-message");
    for letter in "Start the horn".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    click(&mut runtime, "commit-submit");
    assert!(runtime.find("commit-submit").is_none());
    let (number, payload) = started(&runtime);
    let thread = "t1";
    assert_eq!(
        payload,
        json!({"actionId": payload["actionId"], "cwd": "/work/lighthouse", "action": "commit",
            "commitMessage": "Start the horn", "filePaths": ["src/signal/horn.rs"],
            "expectedBranch": "feat/fog-signal", "threadId": thread})
    );
    assert!(says(&runtime, "Starting source control action..."));
    let phase = json!({"kind": "phase_started", "phase": "commit", "label": "Committing..."});
    hear(&mut runtime, number, News::Values(vec![phase]));
    assert!(says(&runtime, "Committing..."));
    let done = json!({"kind": "action_finished", "result": {
        "commit": {"status": "created"}, "branch": {"status": "skipped_not_requested"},
        "pr": {"status": "skipped_not_requested"},
        "toast": {"title": "Committed abc1234", "description": "Start the horn"}}});
    hear(&mut runtime, number, News::Values(vec![done]));
    hear(&mut runtime, number, News::Ended(None));
    assert!(says(&runtime, "Committed abc1234. Start the horn"));
}

/// It opens with the keyboard on the branch, as the web app's does, not on the "×": a space or Return
/// typed before the message field is pressed opens the branches and closes nothing.
#[test]
fn the_commit_dialog_opens_with_the_keyboard_on_the_branch() {
    for key in [rune::Key::Text(" ".into()), rune::Key::Enter] {
        let mut runtime = scene("git-menu");
        click(&mut runtime, "git-commit");
        runtime.key(rune::KeyEvent::from(key.clone()));
        settle(&mut runtime);
        assert!(runtime.find("commit-submit").is_some(), "{key:?} closed it");
        assert!(runtime.find("commit-on-new").is_some(), "{key:?}");
        // The key of the button still commits from there.
        let mac = cfg!(target_os = "macos");
        let mods = rune::Mods {
            cmd: mac,
            ctrl: !mac,
            ..rune::Mods::default()
        };
        runtime.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods,
        });
        settle(&mut runtime);
        assert!(
            runtime.find("commit-submit").is_none(),
            "{key:?}: no commit"
        );
    }
}

/// The key of the button commits from "Cancel" and the cross too, which it does not press.
#[test]
fn the_key_of_a_commit_is_heard_from_every_button_of_the_dialog() {
    for held in ["commit-cancel", "commit-close"] {
        let mut runtime = scene("commit");
        runtime.update(move |_, tx| tx.focus(held, true));
        settle(&mut runtime);
        let mac = cfg!(target_os = "macos");
        let mods = rune::Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..rune::Mods::default()
        };
        runtime.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods,
        });
        settle(&mut runtime);
        let (_, payload) = started(&runtime);
        assert_eq!(payload["action"], "commit", "{held}");
    }
}

/// The list of the branches lies over the dialog: nothing in it moves, and Escape closes the list alone.
/// A choice by the keys goes back to the button, and the commit goes there.
#[test]
fn the_branch_of_a_commit_is_chosen_from_a_list_that_floats() {
    let mut runtime = scene("git-menu");
    click(&mut runtime, "git-commit");
    let high = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let button = all.find(|one| one.key.as_deref() == Some("commit-submit"));
        button.expect("the button").rect[1]
    };
    let focused = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.find(|one| one.focused).and_then(|one| one.key)
    };
    let before = high(&runtime);
    let press = |runtime: &mut Runtime<App>, key: rune::Key| {
        runtime.key(rune::KeyEvent::from(key));
        settle(runtime);
    };
    press(&mut runtime, rune::Key::Down);
    assert!(runtime.find("commit-branches").is_some());
    assert!((high(&runtime) - before).abs() < 0.5, "the dialog moved");
    assert_eq!(focused(&runtime).as_deref(), Some("commit-on-current"));
    press(&mut runtime, rune::Key::Escape);
    assert!(runtime.find("commit-branches").is_none());
    assert!(runtime.find("commit-submit").is_some(), "only the list");
    assert_eq!(focused(&runtime).as_deref(), Some("commit-branch"));

    press(&mut runtime, rune::Key::Enter);
    press(&mut runtime, rune::Key::Down);
    press(&mut runtime, rune::Key::Enter);
    assert!(runtime.find("commit-branches").is_none());
    assert_eq!(focused(&runtime).as_deref(), Some("commit-branch"));
    click(&mut runtime, "commit-submit");
    let (_, payload) = started(&runtime);
    assert_eq!(payload["featureBranch"], true);
}

#[test]
fn a_long_branch_makes_room_for_new_branch_in_the_list() {
    let runtime = scene("commit-branches-long");
    let all = runtime.elements();
    let of = |end: &str| {
        let mut all = all.iter();
        let one = all.find(|one| one.path.ends_with(end));
        one.unwrap_or_else(|| panic!("no {end}")).rect
    };
    let list = of("/commit-branches");
    let words = of("/commit-on-new/menu-words");
    let from = of("/commit-on-new/menu-detail");
    assert!(words[2] > 60.0, "\"New branch\" is {} wide", words[2]);
    assert!(words[0] + words[2] <= from[0] + 0.5);
    assert!(from[2] > 60.0 && from[0] + from[2] <= list[0] + list[2]);
}

/// Return is a new line of the message, and the key the button names commits from the field.
#[test]
fn the_message_of_a_commit_has_lines_and_is_sent_with_the_key_of_the_button() {
    let mut runtime = scene("commit");
    click(&mut runtime, "commit-message");
    let mut press = |key: rune::Key, command: bool| {
        let mac = cfg!(target_os = "macos");
        let mods = rune::Mods {
            cmd: command,
            ctrl: command && !mac,
            logo: command && mac,
            ..rune::Mods::default()
        };
        runtime.key(rune::KeyEvent { key, mods });
        settle(&mut runtime);
        runtime.find("commit-submit").is_some()
    };
    assert!(press(rune::Key::Text("Horn".to_owned()), false));
    assert!(press(rune::Key::Enter, false));
    assert!(press(rune::Key::Text("Louder".to_owned()), false));
    assert!(!press(rune::Key::Enter, true));
    let (_, payload) = started(&runtime);
    assert_eq!(payload["commitMessage"], "Horn\nLouder");
}

#[test]
fn a_failed_commit_says_why_and_keeps_its_message() {
    let mut runtime = scene("commit");
    click(&mut runtime, "commit-message");
    runtime.key(rune::KeyEvent::from(rune::Key::Text("Horn".to_owned())));
    settle(&mut runtime);
    click(&mut runtime, "commit-submit");
    let (number, _) = started(&runtime);
    let refusal = Refusal {
        tag: "GitCommandError".to_owned(),
        text: r#"{"detail":"A hook said no."}"#.to_owned(),
    };
    hear(&mut runtime, number, News::Ended(Some(refusal)));
    let said = crate::window::toast("Commit failed", "A hook said no.");
    assert_eq!(crate::window::toasted(&runtime), said);
    assert!(runtime.find("git-progress").is_none());
    click(&mut runtime, "git-options");
    click(&mut runtime, "git-commit");
    let main = runtime.state.main().expect("the main screen");
    let dialog = main.commits.dialog.as_ref().expect("the dialog");
    assert_eq!(dialog.message.text, "Horn");
}

#[test]
fn the_message_of_a_failed_commit_stays_with_its_folder() {
    // The open thread works in another folder from now on.
    fn in_folder(runtime: &mut Runtime<App>, cwd: &'static str) {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let mut shell = (*view.shell).clone();
            let row = shell.threads.iter_mut().find(|row| row.id == "t1");
            std::sync::Arc::make_mut(row.expect("t1")).cwd = cwd.into();
            view.shell = std::sync::Arc::new(shell);
            main.show_at_once(view);
        });
        status(runtime, on_main(true, 0));
    }
    fn offered(runtime: &mut Runtime<App>) -> String {
        click(runtime, "git-options");
        click(runtime, "git-commit");
        let main = runtime.state.main().expect("the main screen");
        let dialog = main.commits.dialog.as_ref().expect("the dialog");
        let message = dialog.message.text.to_string();
        let main = runtime.state.main_mut().expect("the main screen");
        main.close_commit_dialog();
        settle(runtime);
        message
    }
    let mut runtime = scene("commit");
    click(&mut runtime, "commit-message");
    runtime.key(rune::KeyEvent::from(rune::Key::Text("Horn".to_owned())));
    settle(&mut runtime);
    click(&mut runtime, "commit-submit");
    let (number, _) = started(&runtime);
    hear(&mut runtime, number, News::Ended(None));
    in_folder(&mut runtime, "/work/harbour-map");
    assert_eq!(offered(&mut runtime), "");
    in_folder(&mut runtime, "/work/lighthouse");
    assert_eq!(offered(&mut runtime), "Horn");
}

#[test]
fn a_push_of_the_default_branch_asks_first() {
    let mut runtime = scene("git");
    status(&mut runtime, on_main(false, 2));
    click(&mut runtime, "git-push-button");
    assert!(says(&runtime, "Push to default ref?"));
    // Without changes there is nothing to name a branch after.
    let before = actions(&runtime).len();
    runtime.click("question-branch");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), before);
    click(&mut runtime, "question-continue");
    let (_, payload) = started(&runtime);
    assert_eq!(payload["action"], "push");
    assert_eq!(payload["expectedBranch"], "main");
    assert_eq!(payload.get("featureBranch"), None);
}

#[test]
fn a_commit_and_push_can_go_to_a_branch_of_its_own() {
    let mut runtime = scene("git");
    status(&mut runtime, on_main(true, 0));
    click(&mut runtime, "git-options");
    click(&mut runtime, "git-commit-push");
    assert!(says(&runtime, "Commit & push to default ref?"));
    click(&mut runtime, "question-branch");
    let (_, payload) = started(&runtime);
    assert_eq!(payload["action"], "commit_push");
    assert_eq!(payload["featureBranch"], true);
}

/// The server knows nothing of a new thread: a branch made beside it is written down in the thread
/// that is still being written, and its folder is read again (`persistThreadBranchSync`).
#[test]
fn a_branch_made_beside_a_new_thread_is_its_branch() {
    let mut runtime = scene("new-thread");
    // The state of the new thread's folder is followed once the server is heard.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_at_once(main.view.clone());
    });
    settle(&mut runtime);
    if runtime.find("card-branch").is_none() {
        click(&mut runtime, "details-toggle");
    }
    // The card starts without the buttons of git.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("gitActions", true);
    });
    status(&mut runtime, on_main(true, 0));
    click(&mut runtime, "git-options");
    click(&mut runtime, "git-commit-push");
    click(&mut runtime, "question-branch");
    let (number, payload) = started(&runtime);
    let main = runtime.state.main().expect("the main screen");
    let folder = main.new_draft().expect("the new thread").folder();
    assert_eq!(payload["cwd"], folder);
    let read = calls(&runtime, "vcs.listRefs").len();
    let done = json!({"kind": "action_finished", "result": {
        "commit": {"status": "created"}, "branch": {"status": "created", "name": "feat/lamp"},
        "pr": {"status": "skipped_not_requested"}, "toast": {"title": "Pushed abc1234"}}});
    hear(&mut runtime, number, News::Values(vec![done]));
    hear(&mut runtime, number, News::Ended(None));
    let main = runtime.state.main().expect("the main screen");
    let draft = main.new_draft().expect("the new thread");
    assert_eq!(
        draft.base().map(|base| base.name.as_str()),
        Some("feat/lamp")
    );
    assert_eq!(calls(&runtime, "vcs.listRefs").len(), read + 1);
    assert!(calls(&runtime, "orchestration.dispatchCommand").is_empty());
}

/// A key given to "Commit and push" asks and does the same, and says what came of it over the
/// window, as the buttons may be hidden.
#[test]
fn a_key_commits_and_pushes() {
    let mut runtime = scene("git");
    status(&mut runtime, on_main(false, 0));
    let run = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("the main screen");
            main.run_command("git.commitPush", 0, tx);
        });
        settle(runtime);
    };
    // Nothing to commit.
    let before = actions(&runtime).len();
    run(&mut runtime);
    assert_eq!(actions(&runtime).len(), before);
    status(&mut runtime, on_main(true, 0));
    run(&mut runtime);
    assert!(says(&runtime, "Commit & push to default ref?"));
    click(&mut runtime, "question-continue");
    let (number, payload) = started(&runtime);
    assert_eq!(payload["action"], "commit_push");
    let done = json!({"kind": "action_finished", "result": {
        "commit": {"status": "created"}, "branch": {"status": "skipped_not_requested"},
        "pr": {"status": "skipped_not_requested"}, "toast": {"title": "Pushed abc1234",
            "cta": {"kind": "run_action", "label": "Create PR",
                "action": {"kind": "create_pr"}}}}});
    hear(&mut runtime, number, News::Values(vec![done]));
    hear(&mut runtime, number, News::Ended(None));
    let main = runtime.state.main().expect("the main screen");
    assert!(main.git_success().is_none());
    assert!(says(&runtime, "Pushed abc1234"));
    // The message offers what comes next, which asks as its button does.
    click(&mut runtime, "actions/action");
    let (last, _) = started(&runtime);
    assert_eq!(last, number);
    click(&mut runtime, "question-continue");
    let (_, payload) = started(&runtime);
    assert_eq!(payload["action"], "create_pr");
}

/// The payload of the last request to open something in an editor.
fn opened(runtime: &Runtime<App>) -> Value {
    let found = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == "shell.openInEditor" => {
                Some(call.payload.clone())
            }
            _ => None,
        });
    found.expect("something to open")
}

#[test]
fn the_folder_and_a_changed_file_open_in_an_editor() {
    let mut runtime = scene("git");
    // Where the server has no editor the list says so.
    click(&mut runtime, "environment");
    assert!(says(&runtime, "No installed editors found"));
    click(&mut runtime, "environment");
    assert!(!says(&runtime, "No installed editors found"));
    runtime.update(|app, _| {
        let config = json!({"availableEditors": ["vscode", "file-manager"]});
        app.main_mut().expect("the main screen").set_config(&config);
    });
    settle(&mut runtime);
    click(&mut runtime, "environment");
    click(&mut runtime, "open-in:vscode");
    assert!(runtime.find("open-in:vscode").is_none());
    assert_eq!(
        opened(&runtime),
        json!({"cwd": "/work/lighthouse", "editor": "vscode", "position": {}})
    );
    click(&mut runtime, "git-options");
    click(&mut runtime, "git-commit");
    click(&mut runtime, "file:docs/signal.md/open");
    assert_eq!(opened(&runtime)["cwd"], "/work/lighthouse/docs/signal.md");
    assert_eq!(opened(&runtime)["editor"], "vscode");
}

/// The payload of the last request with this method.
fn asked(runtime: &Runtime<App>, method: &str) -> Option<Value> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
}

#[test]
fn the_card_names_the_pull_request_and_its_page_shows_what_was_read() {
    let mut runtime = scene("pull");
    assert_eq!(
        asked(&runtime, "pullRequests.detail"),
        Some(
            json!({"projectId": "p1", "repository": "keeper/lighthouse", "number": 12,
            "allowStale": false})
        )
    );
    for words in [
        "Start the fog signal at once",
        "No conflicts with main",
        "1 of 2 running",
        "Conversation",
    ] {
        assert!(says(&runtime, words), "no {words}");
    }
    // The page is there again without asking twice.
    let reads = |runtime: &Runtime<App>| {
        let read = |one: &&Action| matches!(one, Action::Call { call, .. } if call.method.starts_with("pullRequests."));
        actions(runtime).iter().filter(read).count()
    };
    let before = reads(&runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface("pull-request:keeper/lighthouse#12");
    });
    settle(&mut runtime);
    assert!(runtime.find("pull-page").is_none());
    assert!(says(&runtime, "#12 Start the fog signal at once"));
    click(&mut runtime, "thread-pull");
    assert!(runtime.find("pull-checks").is_some());
    assert_eq!(reads(&runtime), before);
}

thread_local! {
    /// How far the clock of [`timed_pull`] has been moved on.
    static LATER: Cell<Millis> = const { Cell::new(0) };
}

/// The scene of the pull request's page, with a clock the test moves.
fn timed_pull() -> Runtime<App> {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW + LATER.get());
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "pull")
        .expect("the scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

fn pass(runtime: &mut Runtime<App>, time: Millis) {
    LATER.set(LATER.get() + time);
    // For the pointer too: what comes sooner than a double click at one place is not heard.
    crate::double_press::wait(runtime, time.min(2_000) as f64 / 1_000.0);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<u64> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some(*number),
            _ => None,
        })
        .collect()
}

fn answer_call(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

/// Answers the last call of `method`.
fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let number = calls(runtime, method).pop().expect(method);
    answer_call(runtime, number, answer);
}

fn refusal(tag: &str, text: &str) -> Refusal {
    Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    }
}

/// The scene's pull request as the server answers it, with `changes` over it.
fn pull_detail(changes: Value) -> Value {
    let mut detail = json!({
        "title": "Start the fog signal at once", "body": "", "number": 12,
        "url": "https://github.com/keeper/lighthouse/pull/12",
        "author": {"login": "keeper"}, "state": "open", "isDraft": false,
        "mergeability": "mergeable", "additions": 4, "deletions": 1, "changedFiles": 1,
        "headBranch": "feat/fog-signal", "headSha": "abc123", "baseBranch": "main",
        "checks": [{"name": "build", "status": "success"},
            {"name": "test", "status": "pending"}],
        "capabilities": {"actions": ["merge"], "mergeMethods": ["merge", "squash"]},
        "viewerPermissions": {"actions": ["merge"]},
        "mergeCapabilities": {"merge": true, "squash": true},
    });
    for (key, value) in changes.as_object().expect("an object") {
        detail[key] = value.clone();
    }
    detail
}

/// Lets a read that goes past what the server keeps be answered.
fn answer_read(runtime: &mut Runtime<App>, detail: Result<Value, Refusal>) {
    answer(runtime, "pullRequests.invalidate", Ok(Value::Null));
    answer(runtime, "pullRequests.detail", detail);
}

/// The merge button, pressed and pressed again.
fn confirm(runtime: &mut Runtime<App>) {
    click(runtime, "pull-merge");
    pass(runtime, 800);
    click(runtime, "pull-merge");
}

const QUESTION: &str = "Merge with 1 of 2 running?";

/// The question ends by itself sooner than the slowest double click a system can be set to.
#[test]
fn a_merge_can_be_confirmed_where_the_double_click_is_set_slow() {
    let mut runtime = timed_pull();
    runtime.core_mut().set_system_double_click_interval(5.0);
    click(&mut runtime, "pull-merge");
    pass(&mut runtime, 450);
    click(&mut runtime, "pull-merge");
    assert!(!says(&runtime, "Merging..."));
    pass(&mut runtime, 1_200);
    click(&mut runtime, "pull-merge");
    assert!(says(&runtime, "Merging..."));
}

#[test]
fn a_merge_is_asked_for_twice_and_a_refusal_is_said() {
    let mut runtime = timed_pull();
    click(&mut runtime, "pull-methods");
    click(&mut runtime, "pull-method:squash");
    click(&mut runtime, "pull-merge");
    assert!(says(&runtime, QUESTION));
    // A quick second press, as late as 0.45 s after, merges nothing.
    pass(&mut runtime, 450);
    click(&mut runtime, "pull-merge");
    assert!(says(&runtime, QUESTION));
    assert_eq!(
        calls(&runtime, "pullRequests.invalidate"),
        Vec::<u64>::new()
    );
    pass(&mut runtime, 800);
    click(&mut runtime, "pull-merge");
    assert!(says(&runtime, "Merging..."));
    let sent = asked(&runtime, "pullRequests.invalidate").expect("forgotten");
    assert_eq!(sent["reference"]["number"], 12);
    answer(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    let read = asked(&runtime, "pullRequests.detail").expect("read before the merge");
    assert_eq!(read["allowStale"], false);
    assert_eq!(asked(&runtime, "pullRequests.runAction"), None);
    answer(
        &mut runtime,
        "pullRequests.detail",
        Ok(pull_detail(json!({}))),
    );
    let merge = asked(&runtime, "pullRequests.runAction").expect("the merge");
    assert_eq!(merge["action"], "merge");
    assert_eq!(merge["mergeMethod"], "squash");
    assert_eq!(merge["expectedHeadSha"], "abc123");
    let refused = refusal(
        "PullRequestOperationError",
        r#"{"detail":"A required check has not passed."}"#,
    );
    answer(&mut runtime, "pullRequests.runAction", Err(refused));
    assert_eq!(
        notice(&runtime).as_deref(),
        Some("Could not merge pull request #12. A required check has not passed.")
    );
    // What is on the page is from before: it is read again before a merge is offered.
    assert!(runtime.find("pull-merge").is_none());
    answer_read(&mut runtime, Ok(pull_detail(json!({}))));
    assert!(runtime.find("pull-merge").is_some());
}

#[test]
fn the_question_is_over_once_what_it_was_about_may_have_changed() {
    let mut runtime = timed_pull();
    click(&mut runtime, "pull-merge");
    pass(&mut runtime, 3_000);
    assert!(!says(&runtime, QUESTION));
    // Asked anew, and not merged by a late second press.
    click(&mut runtime, "pull-merge");
    assert!(says(&runtime, QUESTION));
    assert_eq!(
        calls(&runtime, "pullRequests.invalidate"),
        Vec::<u64>::new()
    );
    // Another tab and back.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::Diff);
        main.open_pull();
    });
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));
    // While it is read again it cannot be merged.
    click(&mut runtime, "pull-merge");
    click(&mut runtime, "pull-refresh");
    assert!(!says(&runtime, QUESTION));
    pass(&mut runtime, 800);
    runtime.click("pull-merge");
    runtime.click("pull-merge");
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));
    // Two reads under way: what the earlier one answers late is dropped.
    answer(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    let earlier = calls(&runtime, "pullRequests.detail")
        .pop()
        .expect("a read");
    click(&mut runtime, "pull-refresh");
    answer_read(
        &mut runtime,
        Ok(pull_detail(json!({"title": "As it is now"}))),
    );
    answer_call(
        &mut runtime,
        earlier,
        Ok(pull_detail(json!({"title": "As it was"}))),
    );
    assert!(says(&runtime, "As it is now"));
    assert!(!says(&runtime, "As it was"));
}

#[test]
fn an_address_that_is_not_the_webs_is_not_handed_to_the_system() {
    let mut runtime = scene("pull");
    click(&mut runtime, "pull-refresh");
    let odd = json!({"url": "file:///etc/hosts"});
    answer_read(&mut runtime, Ok(pull_detail(odd)));
    click(&mut runtime, "pull-number");
    assert_eq!(
        crate::window::toasted(&runtime),
        crate::window::toast("Unable to open link", "file:///etc/hosts")
    );
}

#[test]
fn a_merge_without_an_answer_may_have_happened() {
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    answer_read(&mut runtime, Ok(pull_detail(json!({}))));
    let lost = refusal(talia_native_client::NOT_REACHED, "The connection broke.");
    answer(&mut runtime, "pullRequests.runAction", Err(lost.clone()));
    let words = "No answer came; pull request #12 may have been merged";
    assert_eq!(notice(&runtime).as_deref(), Some(words));
    assert!(runtime.find("pull-merge").is_none());
    // The read after it fails too: said above the old page, with nothing to press on it.
    answer_read(&mut runtime, Err(lost));
    assert!(says(&runtime, "The connection broke."));
    assert!(says(&runtime, "Start the fog signal at once"));
    assert!(runtime.find("pull-merge").is_none());
    // The message lies over the end of the header.
    crate::window::close_messages(&mut runtime, pass);
    click(&mut runtime, "pull-refresh");
    answer_read(&mut runtime, Ok(pull_detail(json!({"state": "merged"}))));
    assert!(says(&runtime, "Merged into main"));
}

#[test]
fn what_changed_while_it_was_asked_is_not_merged() {
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    answer_read(&mut runtime, Ok(pull_detail(json!({"headSha": "def456"}))));
    assert_eq!(asked(&runtime, "pullRequests.runAction"), None);
    assert_eq!(
        notice(&runtime).as_deref(),
        Some("Pull request #12 has changed. Look at it again before merging.")
    );
    assert!(!says(&runtime, QUESTION));
}

#[test]
fn no_merge_is_offered_where_the_host_merges_by_itself_or_as_a_stack() {
    let mut runtime = timed_pull();
    click(&mut runtime, "pull-refresh");
    let queued = json!({"mergeQueue": {"state": "queued", "position": 3}});
    answer_read(&mut runtime, Ok(pull_detail(queued)));
    assert!(says(&runtime, "Queued (#3, waiting)"));
    assert!(runtime.find("pull-merge").is_none());
    let stacks = json!({"capabilities": {"actions": ["merge"], "mergeMethods": ["merge"],
        "stacks": true, "stackActions": true}});
    click(&mut runtime, "pull-refresh");
    answer_read(&mut runtime, Ok(pull_detail(stacks.clone())));
    assert!(says(&runtime, "Checking stack membership…"));
    assert!(runtime.find("pull-merge").is_none());
    answer(&mut runtime, "pullRequests.stack", Ok(Value::Null));
    assert!(runtime.find("pull-merge").is_some());
    click(&mut runtime, "pull-refresh");
    answer_read(&mut runtime, Ok(pull_detail(stacks)));
    // What the host said before the refresh counts no more.
    assert!(runtime.find("pull-merge").is_none());
    answer(
        &mut runtime,
        "pullRequests.stack",
        Ok(json!({"id": "s", "layers": []})),
    );
    assert!(runtime.find("pull-merge").is_none());
}

/// What the newest message over the window says.
fn notice(runtime: &Runtime<App>) -> Option<String> {
    let main = runtime.state.main().expect("the main screen");
    let newest = main.notices_said().into_iter().next();
    newest.map(|(_, title, _)| title)
}

fn sent(runtime: &Runtime<App>) -> usize {
    calls(runtime, "pullRequests.runAction").len()
}

const CHANGED: &str = "Pull request #12 has changed. Look at it again before merging.";

fn failing() -> Value {
    json!({"checks": [{"name": "build", "status": "success"},
        {"name": "test", "status": "failure"}]})
}

fn passed() -> Value {
    json!({"checks": [{"name": "build", "status": "success"},
        {"name": "test", "status": "success"}]})
}

#[test]
fn another_base_other_checks_or_a_withdrawn_offer_are_not_merged() {
    for changes in [
        json!({"baseBranch": "release"}),
        failing(),
        json!({"mergeability": "conflicting"}),
        json!({"headSha": null}),
    ] {
        let mut runtime = timed_pull();
        confirm(&mut runtime);
        answer_read(&mut runtime, Ok(pull_detail(changes.clone())));
        assert_eq!(sent(&runtime), 0, "{changes}");
        assert_eq!(notice(&runtime).as_deref(), Some(CHANGED), "{changes}");
        assert!(!says(&runtime, "Merging..."), "{changes}");
    }
    // Checks that have since passed only take the warning away.
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    answer_read(&mut runtime, Ok(pull_detail(passed())));
    assert_eq!(sent(&runtime), 1);
}

fn of_checks(checks: &[(&str, &str)]) -> Value {
    let checks: Vec<Value> = { checks.iter() }
        .map(|(name, status)| json!({"name": name, "status": status}))
        .collect();
    json!({ "checks": checks })
}

#[test]
fn the_checks_in_the_way_are_compared_one_by_one() {
    for (before, after, merges) in [
        // Another of the two fails now, and the question's words are the same.
        (
            of_checks(&[("lint", "failure"), ("test", "success")]),
            of_checks(&[("lint", "success"), ("test", "failure")]),
            0,
        ),
        // One that had passed waits to be let run.
        (
            of_checks(&[("build", "success"), ("deploy", "success")]),
            of_checks(&[("build", "success"), ("deploy", "action-required")]),
            0,
        ),
        // A check of a name that several have.
        (
            of_checks(&[("test", "pending"), ("test", "success")]),
            of_checks(&[("test", "pending"), ("test", "pending")]),
            0,
        ),
        // Fewer are still running.
        (
            of_checks(&[("a", "pending"), ("b", "pending")]),
            of_checks(&[("a", "success"), ("b", "pending")]),
            1,
        ),
    ] {
        let mut runtime = timed_pull();
        click(&mut runtime, "pull-refresh");
        answer_read(&mut runtime, Ok(pull_detail(before)));
        confirm(&mut runtime);
        answer_read(&mut runtime, Ok(pull_detail(after.clone())));
        assert_eq!(sent(&runtime), merges, "{after}");
    }
}

#[test]
fn a_confirmed_merge_waits_for_the_host_to_say_there_is_no_stack() {
    let stacks = json!({"capabilities": {"actions": ["merge"], "mergeMethods": ["merge"],
        "stacks": true, "stackActions": true}});
    for (answered, merges) in [
        (Ok(Value::Null), 1),
        (Ok(json!({"id": "s", "layers": []})), 0),
        (
            Err(refusal("PullRequestOperationError", "No such luck.")),
            0,
        ),
    ] {
        let mut runtime = timed_pull();
        click(&mut runtime, "pull-refresh");
        answer_read(&mut runtime, Ok(pull_detail(stacks.clone())));
        answer(&mut runtime, "pullRequests.stack", Ok(Value::Null));
        confirm(&mut runtime);
        answer_read(&mut runtime, Ok(pull_detail(stacks.clone())));
        assert_eq!(sent(&runtime), 0);
        assert!(says(&runtime, "Merging..."));
        answer(&mut runtime, "pullRequests.stack", answered.clone());
        assert_eq!(sent(&runtime), merges);
        assert_eq!(says(&runtime, "Merging..."), merges == 1);
        // Where no button is left, the page says why.
        let stacked = answered.is_ok_and(|stack| !stack.is_null());
        assert_eq!(says(&runtime, STACKED), stacked);
    }
}

const STACKED: &str = "It is part of a stack, which is merged as a whole.";

#[test]
fn a_confirmation_that_cannot_be_read_again_leaves_no_promise_on_the_page() {
    let stacks = json!({"capabilities": {"actions": ["merge"], "mergeMethods": ["merge"],
        "stacks": true, "stackActions": true}});
    let mut runtime = timed_pull();
    click(&mut runtime, "pull-refresh");
    answer_read(&mut runtime, Ok(pull_detail(stacks)));
    answer(&mut runtime, "pullRequests.stack", Ok(Value::Null));
    confirm(&mut runtime);
    let offline = refusal(
        talia_native_client::NOT_REACHED,
        talia_native_client::NOT_CONNECTED,
    );
    answer(&mut runtime, "pullRequests.invalidate", Err(offline));
    assert!(says(&runtime, talia_native_client::NOT_CONNECTED));
    assert!(!says(&runtime, "Checking stack membership…"));
    assert!(runtime.find("pull-merge").is_none());
}

/// Whether the call of `method` that was made last is asked again after a broken connection.
fn asks_again(runtime: &Runtime<App>, method: &str) -> bool {
    let found = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.asks_again()),
            _ => None,
        });
    found.expect(method)
}

#[test]
fn nothing_of_a_confirmed_merge_is_asked_again_later_and_the_choice_stays() {
    let mut runtime = timed_pull();
    assert!(asks_again(&runtime, "pullRequests.detail"));
    click(&mut runtime, "pull-merge");
    pass(&mut runtime, 800);
    let config = json!({"settings": {"pullRequestMergeMethod": "squash"}});
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").set_config(&config);
    });
    click(&mut runtime, "pull-merge");
    assert!(!asks_again(&runtime, "pullRequests.invalidate"));
    // What was confirmed is what stays chosen: there is no list of ways beside it.
    assert!(runtime.find("pull-methods").is_none());
    assert!(runtime.find("pull-method:squash").is_none());
    answer(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    assert!(!asks_again(&runtime, "pullRequests.detail"));
    answer(
        &mut runtime,
        "pullRequests.detail",
        Ok(pull_detail(json!({}))),
    );
    assert!(!asks_again(&runtime, "pullRequests.runAction"));
}

#[test]
fn a_host_that_did_not_answer_the_merge_may_have_merged() {
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    answer_read(&mut runtime, Ok(pull_detail(json!({}))));
    let reads = calls(&runtime, "pullRequests.detail").len();
    let error = refusal(
        "PullRequestOperationError",
        r#"{"operation": "runAction", "detail": "Could not reach GitHub at github.com."}"#,
    );
    answer(&mut runtime, "pullRequests.runAction", Err(error));
    let words = "Could not reach GitHub at github.com. Pull request #12 may have been merged.";
    assert_eq!(notice(&runtime).as_deref(), Some(words));
    answer(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    assert_eq!(calls(&runtime, "pullRequests.detail").len(), reads + 1);
}

#[test]
fn a_taken_merge_is_followed_up_also_when_the_read_after_it_fails_or_is_replaced() {
    let merged = |runtime: &mut Runtime<App>| {
        confirm(runtime);
        answer_read(runtime, Ok(pull_detail(json!({}))));
        answer(runtime, "pullRequests.runAction", Ok(Value::Null));
    };
    let mut runtime = timed_pull();
    merged(&mut runtime);
    let lost = refusal("PullRequestOperationError", "No such luck.");
    answer_read(&mut runtime, Err(lost));
    let words = "Pull request #12 may not be merged yet; it could not be read to check.";
    assert_eq!(notice(&runtime).as_deref(), Some(words));
    let mut runtime = timed_pull();
    merged(&mut runtime);
    click(&mut runtime, "pull-refresh");
    answer_read(&mut runtime, Ok(pull_detail(json!({}))));
    let words = "Not merged yet: pull request #12 is still open.";
    assert_eq!(notice(&runtime).as_deref(), Some(words));
}

#[test]
fn leaving_the_window_ends_the_question() {
    let mut runtime = timed_pull();
    click(&mut runtime, "pull-merge");
    assert!(says(&runtime, QUESTION));
    runtime.window_focus(false);
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));
}

#[test]
fn a_merge_that_was_confirmed_is_not_sent_without_a_fresh_read_in_time() {
    let lost = || refusal(talia_native_client::NOT_REACHED, "The connection broke.");
    let could_not = "Could not merge pull request #12. The connection broke.";
    // The server could not be told to forget: it is not asked again later.
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    let reads = calls(&runtime, "pullRequests.detail").len();
    answer(&mut runtime, "pullRequests.invalidate", Err(lost()));
    assert_eq!(calls(&runtime, "pullRequests.detail").len(), reads);
    assert_eq!(
        (notice(&runtime).as_deref(), sent(&runtime)),
        (Some(could_not), 0)
    );
    assert!(!says(&runtime, "Merging..."));
    // The read fails.
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    answer_read(&mut runtime, Err(lost()));
    assert_eq!(
        (notice(&runtime).as_deref(), sent(&runtime)),
        (Some(could_not), 0)
    );
    assert!(runtime.find("pull-merge").is_none());
    // The answer comes after the machine has slept.
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    answer(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    pass(&mut runtime, 20_000);
    answer(
        &mut runtime,
        "pullRequests.detail",
        Ok(pull_detail(json!({}))),
    );
    let late = "Could not merge pull request #12. Reading it again took more than 15 seconds. \
                Nothing was sent.";
    assert_eq!(
        (notice(&runtime).as_deref(), sent(&runtime)),
        (Some(late), 0)
    );
}

#[test]
fn a_confirmed_merge_goes_on_in_another_tab_and_says_what_became_of_it() {
    let queued = json!({"mergeQueue": {"state": "queued", "position": 1}});
    let armed = json!({"autoMergeEnabled": true});
    for (after, words) in [
        (queued, Some("Not merged yet: pull request #12 is queued.")),
        (
            armed,
            Some("Not merged yet: auto-merge is on for pull request #12."),
        ),
        (
            json!({}),
            Some("Not merged yet: pull request #12 is still open."),
        ),
        (json!({"state": "merged"}), None),
    ] {
        let mut runtime = timed_pull();
        confirm(&mut runtime);
        runtime.update(|app, _| {
            app.main_mut()
                .expect("the main screen")
                .open_surface(Surface::Diff);
        });
        settle(&mut runtime);
        answer_read(&mut runtime, Ok(pull_detail(json!({}))));
        assert_eq!(sent(&runtime), 1);
        answer(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
        answer_read(&mut runtime, Ok(pull_detail(after)));
        assert_eq!(notice(&runtime).as_deref(), words);
    }
}

#[test]
fn a_merge_that_never_left_is_not_one_that_may_have_happened() {
    let mut runtime = timed_pull();
    confirm(&mut runtime);
    answer_read(&mut runtime, Ok(pull_detail(json!({}))));
    let offline = refusal(
        talia_native_client::NOT_REACHED,
        talia_native_client::NOT_CONNECTED,
    );
    answer(&mut runtime, "pullRequests.runAction", Err(offline));
    let words = "Could not merge pull request #12. Not connected.";
    assert_eq!(notice(&runtime).as_deref(), Some(words));
}

#[test]
fn the_second_press_sends_what_the_first_named_and_nothing_changes_meanwhile() {
    let mut runtime = timed_pull();
    click(&mut runtime, "pull-merge");
    runtime.update(|app, _| {
        let config = json!({"settings": {"pullRequestMergeMethod": "squash"}});
        app.main_mut().expect("the main screen").set_config(&config);
    });
    pass(&mut runtime, 800);
    click(&mut runtime, "pull-merge");
    assert!(runtime.find("pull-methods").is_none());
    assert!(runtime.find("pull-method:squash").is_none());
    answer_read(&mut runtime, Ok(pull_detail(json!({}))));
    let merge = asked(&runtime, "pullRequests.runAction").expect("the merge");
    assert_eq!(merge["mergeMethod"], "merge");
}

#[test]
fn the_question_ends_on_escape_a_press_elsewhere_and_another_thread() {
    let mut runtime = timed_pull();
    click(&mut runtime, "pull-merge");
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));
    click(&mut runtime, "pull-merge");
    click(&mut runtime, "pull-checks");
    assert!(!says(&runtime, QUESTION));
    click(&mut runtime, "pull-merge");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_thread("t2");
        main.open_thread("t1");
    });
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));
}

#[test]
fn commits_pushed_between_two_reads_are_said_and_a_page_without_a_head_offers_no_merge() {
    let mut runtime = timed_pull();
    assert!(runtime.find("pull-pushed").is_none());
    click(&mut runtime, "pull-refresh");
    answer_read(&mut runtime, Ok(pull_detail(json!({"headSha": "def456"}))));
    assert!(runtime.find("pull-pushed").is_some());
    click(&mut runtime, "pull-refresh");
    answer_read(&mut runtime, Ok(pull_detail(json!({"headSha": null}))));
    assert!(runtime.find("pull-merge").is_none());
}

#[test]
fn the_server_understands_the_read_of_a_pull_request() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let user = home.path().join("home");
    let (server, link) = tokio.block_on(async {
        let server = talia_native_testing::Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&user);
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread_row().is_some())
    });
    // This server can neither link a pull request nor make one without a forge: the page is
    // opened by hand.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::PullRequest {
            project: None,
            host: None,
            repository: "keeper/lamp".to_owned(),
            number: 7,
        });
    });
    runtime.frame(FRAME);
    // The project has no forge, so the server says why it cannot read it; it says so only to a
    // request it understood.
    until(&mut runtime, "the server's answer", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.pull_page().is_some_and(|page| page.error.is_some())
    });
    let main = runtime.state.main().expect("the main screen");
    let error = main.pull_page().and_then(|page| page.error.clone());
    let error = error.unwrap_or_default();
    assert!(!error.contains("Expected"), "not understood: {error}");
    eprintln!("the server's words: {error}");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Runs git in `folder` with the temporary home and returns what it prints.
fn git(home: &Path, folder: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("HOME", home)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn type_in(runtime: &mut Runtime<App>, key: &str, words: &str) {
    runtime.click(key);
    for letter in words.chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
}

#[test]
fn a_commit_and_a_push_against_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let user = home.path().join("home");
    let folder = home.path().join("project");
    let remote = home.path().join("remote.git");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    std::fs::create_dir_all(&user).expect("the home");
    let identity = "[user]\n\tname = Keeper\n\temail = keeper@example.invalid\n";
    std::fs::write(user.join(".gitconfig"), identity).expect("who commits");
    let run = |folder: &Path, args: &[&str]| git(&user, folder, args);
    run(&folder, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(folder.join("lamp.txt"), "off\n").expect("a file");
    run(&folder, &["add", "-A"]);
    run(&folder, &["commit", "--quiet", "--message=start"]);
    let bare = remote.to_str().expect("a path");
    run(home.path(), &["init", "--quiet", "--bare", bare]);
    run(&folder, &["remote", "add", "origin", bare]);
    run(
        &folder,
        &["push", "--quiet", "--set-upstream", "origin", "main"],
    );
    std::fs::write(folder.join("lamp.txt"), "on\n").expect("a change");

    let (server, link) = tokio.block_on(async {
        let server = talia_native_testing::Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&user);
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the main screen", |runtime| {
        runtime.state.main().is_some()
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("gitActions", true);
    });
    // The branch is waited for too. Until the checkout is read there is none, and the Git
    // buttons stand in a row of their own; they move to the branch's row when it arrives, and a
    // press in the frame of that move reaches no button (finding 325, seen here; finding 301 is
    // a press lost as silently). The app still does that: a person has to press again.
    until(&mut runtime, "the status of the checkout", |runtime| {
        let main = runtime.state.main();
        main.and_then(|main| main.git())
            .is_some_and(|status| status.has_changes && status.files.len() == 1)
            && runtime.find("branch").is_some()
            && runtime.find("git-options").is_some()
    });

    runtime.click("git-options");
    runtime.frame(FRAME);
    runtime.click("git-commit");
    runtime.frame(FRAME);
    type_in(&mut runtime, "commit-message", "Light the lamp");
    runtime.click("commit-submit");
    until(&mut runtime, "the commit", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.notice, None);
        main.git_success()
            .is_some_and(|success| success.title.starts_with("Committed "))
    });
    assert_eq!(
        run(&folder, &["log", "-1", "--format=%s"]),
        "Light the lamp"
    );

    until(&mut runtime, "a commit to push", |runtime| {
        let main = runtime.state.main();
        main.and_then(|main| main.git())
            .is_some_and(|status| status.ahead == 1 && !status.has_changes)
    });
    runtime.click("git-push-button");
    runtime.frame(FRAME);
    runtime.click("question-continue");
    until(&mut runtime, "the push", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.notice, None);
        !main.git_busy() && main.git().is_some_and(|status| status.ahead == 0)
    });
    let pushed = run(&remote, &["log", "-1", "--format=%s", "main"]);
    assert_eq!(pushed, "Light the lamp");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_checked_out_branch_is_named_where_the_thread_last_ran_on_another() {
    let mut runtime = scene("tools");
    let named = |runtime: &Runtime<App>, branch: &str| {
        let elements = runtime.elements();
        let label = format!("Branch: {branch}");
        elements
            .iter()
            .any(|one| one.label.as_deref() == Some(label.as_str()))
    };
    assert!(named(&runtime, "feat/fog-signal"));
    // Someone switches outside the app. The server says so, and the thread keeps its record.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let changes = main.view.changes.as_mut().expect("a checkout");
        changes.branch = Some("otherside".into());
    });
    settle(&mut runtime);
    // On the details card, and under the field once the card is put away.
    for card in [true, false] {
        runtime.update(|app, _| {
            app.main_mut().expect("the main screen").hide_details(!card);
        });
        settle(&mut runtime);
        assert!(named(&runtime, "otherside"), "card: {card}");
        assert!(!named(&runtime, "feat/fog-signal"), "card: {card}");
    }
}
