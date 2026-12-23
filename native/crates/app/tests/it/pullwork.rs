//! "Fix", "Resolve", "Ready" and watching, on a thread's pull request.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::client::Event;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| one.accessible_name.is_some_and(|name| name.contains(words)))
}

/// The requests of this method, with their numbers.
fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn words(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

#[test]
fn fix_writes_the_task_into_the_field_and_sends_nothing() {
    let mut runtime = scene("pull-fix");
    let before = words(&runtime);
    let commands = sent(&runtime, "orchestration.dispatchCommand").len();
    press(&mut runtime, "pull-card-fix");
    let written = words(&runtime);
    assert!(written.starts_with(&before));
    assert!(written.contains("Fix the actionable findings on PR #52, titled `Start the horn"));
    assert!(written.contains("> test: 2 failed"));
    assert!(written.contains("[#52](t3-context://v1/review-comment/"));
    assert!(says(&runtime, "Added to the composer"));
    assert_eq!(
        sent(&runtime, "orchestration.dispatchCommand").len(),
        commands
    );
    // Once is enough.
    press(&mut runtime, "pull-card-fix");
    assert_eq!(words(&runtime).trim_end(), written.trim_end());
}

#[test]
fn resolve_writes_about_the_conflicts() {
    let mut runtime = scene("pull-resolve");
    press(&mut runtime, "pull-card-resolve");
    let written = words(&runtime);
    assert!(written.contains("conflicts with its base branch `horn/clock`"));
    assert!(!written.contains("t3-context://"));
}

#[test]
fn ready_is_asked_once_and_a_refusal_is_said() {
    let mut runtime = scene("pull-ready");
    press(&mut runtime, "pull-card-ready");
    let asked = sent(&runtime, "pullRequests.runAction");
    let (number, payload) = asked.last().expect("a request").clone();
    assert_eq!(payload["action"], "ready");
    assert_eq!(payload["number"], 52);
    assert_eq!(payload["repository"], "harbour/lighthouse");
    runtime.click("pull-card-ready");
    settle(&mut runtime);
    assert_eq!(sent(&runtime, "pullRequests.runAction").len(), asked.len());
    let why = Refusal {
        tag: "Refused".into(),
        text: "You may not.".into(),
    };
    answer(&mut runtime, number, Err(why));
    assert!(says(&runtime, "Could not mark #52 ready for review"));
    // What the host has is read again.
    assert!(!sent(&runtime, "pullRequests.invalidate").is_empty());
}

#[test]
fn a_lost_answer_is_not_called_a_failure() {
    let mut runtime = scene("pull-ready");
    press(&mut runtime, "pull-card-ready");
    let (number, _) = sent(&runtime, "pullRequests.runAction")
        .pop()
        .expect("a request");
    let why = Refusal {
        tag: NOT_REACHED.into(),
        text: "The connection broke.".into(),
    };
    answer(&mut runtime, number, Err(why));
    assert!(says(
        &runtime,
        "No answer came; #52 may have been marked ready"
    ));
    assert!(!says(&runtime, "Could not mark"));
}

#[test]
fn a_rows_menu_watches_and_stops_watching() {
    let mut runtime = scene("pull-watch");
    press(&mut runtime, "pull-watch");
    let (_, command) = sent(&runtime, "orchestration.dispatchCommand")
        .pop()
        .expect("a command");
    assert_eq!(
        command,
        json!({"type": "thread.pull-request.watch", "threadId": "t1", "host": "github.com",
            "repository": "harbour/lighthouse", "number": 52, "watching": false,
            "commandId": command["commandId"]})
    );
    // One that is not watched.
    press(
        &mut runtime,
        "pull-menu:github.com/harbour/lighthouse#47-trigger",
    );
    press(&mut runtime, "pull-watch");
    let (_, command) = sent(&runtime, "orchestration.dispatchCommand")
        .pop()
        .expect("a command");
    assert_eq!(command["number"], 47);
    assert_eq!(command["watching"], true);
}

#[test]
fn the_page_offers_them_too() {
    let mut runtime = scene("pull-resolve");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_pull();
    });
    settle(&mut runtime);
    press(&mut runtime, "pull-resolve");
    assert!(words(&runtime).contains("conflicts with its base branch"));
}
