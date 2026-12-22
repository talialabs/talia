//! Commit, push, pull requests and opening things in an editor.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native_client::{Action, Event, News, Refusal};

use crate::{scene, settle};

fn actions(runtime: &Runtime<App>) -> &[Action] {
    match &runtime.state.main().expect("the main screen").server {
        Server::Scripted(actions) => actions,
        Server::Live(_) => panic!("a scene has no server"),
    }
}

/// The number and the payload of the last action of the git that was started.
fn started(runtime: &Runtime<App>) -> (u64, Value) {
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

fn click(runtime: &mut Runtime<App>, key: &str) {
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

fn hear(runtime: &mut Runtime<App>, number: u64, news: News) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Streamed { number, news });
    });
    settle(runtime);
}

/// The server says what the checkout is like now.
fn status(runtime: &mut Runtime<App>, event: Value) {
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").heard_git(&event);
    });
    settle(runtime);
}

fn on_main(changes: bool, ahead: u64) -> Value {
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
    assert!(says(&runtime, "Commit failed. A hook said no."));
    assert!(runtime.find("git-progress").is_none());
    click(&mut runtime, "git-options");
    click(&mut runtime, "git-commit");
    let main = runtime.state.main().expect("the main screen");
    let dialog = main.commits.dialog.as_ref().expect("the dialog");
    assert_eq!(dialog.message.text, "Horn");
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
