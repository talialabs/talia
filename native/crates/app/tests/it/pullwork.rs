//! "Fix", "Resolve", "Ready" and watching, on a thread's pull request.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::client::Event;
use talia_native_client::thread_pulls::Sort;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::beside;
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

/// The message of the conversation, also while a pull request beside it has the keyboard.
fn words(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, talia_native::app::Main::draft_words)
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
fn the_cards_row_says_under_the_title_that_checks_fail() {
    let said = |name: &str| {
        let runtime = scene(name);
        let mut all = runtime.elements().into_iter();
        let row = all.find(|one| one.key.as_deref() == Some("thread-pull"));
        row.expect("the row").label.unwrap_or_default()
    };
    assert_eq!(
        said("pull-fix"),
        "#52 Start the horn on time, 1 of 2 failing"
    );
    // A draft and one in conflict have something else to be done first.
    assert_eq!(said("pull-ready"), "#52 Start the horn on time");
    assert_eq!(said("pull-resolve"), "#52 Start the horn on time");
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
        tag: "PullRequestOperationError".into(),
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

#[test]
fn the_dialog_says_what_its_link_names_once_the_host_answers() {
    let mut runtime = scene("pull-preview");
    assert!(says(
        &runtime,
        "Start the horn on time, Open. #63 keeper wants to merge into horn/clock"
    ));
    let asked = sent(&runtime, "pullRequests.detail");
    let (_, payload) = asked.last().expect("asked");
    assert_eq!(payload["number"], 63);
    assert_eq!(payload["repository"], "harbour/lighthouse");
    // Another number: the old answer is not shown for it.
    runtime.key(rune::KeyEvent::from(rune::Key::Text("4".into())));
    settle(&mut runtime);
    assert!(!says(&runtime, "Start the horn on time, Open."));
    assert!(says(&runtime, "github.com/harbour/lighthouse #634"));
}

#[test]
fn the_tab_lists_linked_issues_above_the_pull_requests() {
    let runtime = scene("pull-issues");
    assert!(says(
        &runtime,
        "Issue #31: The horn is late after a power cut"
    ));
    assert!(says(&runtime, "Linked issues"));
    assert!(says(&runtime, "Pull requests"));
    assert!(
        runtime
            .find("linked-pull:github.com/harbour/lighthouse#51")
            .is_some()
    );
}

#[test]
fn a_row_says_what_was_read_of_its_pull_request_since() {
    let mut runtime = scene("pull-ready");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let links = main.live_pulls();
        let read = links.iter().find(|link| link.number == 52).expect("#52");
        // The row's own words are of ten o'clock and say it is ready; the read one is later.
        assert!(read.snapshot.as_ref().is_some_and(|one| one.is_draft));
    });
}

#[test]
fn the_order_of_the_linked_list_is_still_there_after_a_restart() {
    let home = talia_native_testing::Home::new();
    let kept = talia_native_client::Store::in_home(home.path());
    let mut runtime = scene("pull-watch");
    let store = kept.clone();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.load_preferences(store);
        main.sort_pulls(Sort::Number);
    });
    let id = kept.device().value(Sort::KEPT);
    assert_eq!(id, "number");

    let mut again = scene("pull-watch");
    again.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .load_preferences(kept);
    });
    assert_eq!(main_of(&again).thread_pulls.sort, Sort::Number);
}
