//! From a pull request's page into a thread.

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::app::pull_code::Tab;
use talia_native::issues_scenes;
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native::scenes::NOW;

use crate::beside;
use crate::pulls::press;
use crate::window::main_of;
use crate::{scene_timed, settle};

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn scene(name: &str) -> Runtime<App> {
    scene_timed(name, || NOW + LATER.get())
}

fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

/// An item of the header's menu of more actions.
fn pick(runtime: &mut Runtime<App>, key: &str) {
    reach(runtime, "pull-more-actions");
    press(runtime, key);
}

/// A thread with its pull request open beside it, a comment and all.
fn beside() -> Runtime<App> {
    beside_with(talk_activity())
}

fn beside_with(activity: serde_json::Value) -> Runtime<App> {
    let mut runtime = scene("pull-fix");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull();
    // The card read it already, with nothing said on it.
    main.refresh_pull();
    // An address of its own: when a timeline was looked at is kept by address, for all tests.
    let mut detail = talk_detail();
    detail["url"] = "https://github.com/Harbour/Lighthouse/pull/52".into();
    for (method, answer) in [
        ("pullRequests.invalidate", serde_json::Value::Null),
        ("pullRequests.detail", detail),
        ("pullRequests.activity", activity),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
    settle(&mut runtime);
    runtime
}

fn words(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, talia_native::app::Main::draft_words)
}

#[test]
fn a_question_and_an_explanation_go_into_the_thread_beside() {
    let mut runtime = beside();
    let thread = main_of(&runtime).thread_id().map(str::to_owned);
    pick(&mut runtime, "pull-ask-question");
    let asked = words(&runtime);
    assert!(
        asked.contains("pull-request-context") && asked.contains("#52"),
        "{asked}"
    );
    // What it says of that lies over the menu's button.
    press(&mut runtime, "notice-1/close");
    // Its place takes the second press of a double one.
    LATER.set(LATER.get() + 250);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    pick(&mut runtime, "pull-explain");
    assert!(words(&runtime).contains("Explain this pull request."));
    assert_eq!(main_of(&runtime).thread_id().map(str::to_owned), thread);
}

#[test]
fn a_remark_goes_to_the_chat_with_its_pull_request_once() {
    let mut runtime = beside();
    reach(&mut runtime, "pull-chat:c1");
    let once = words(&runtime);
    assert_eq!(once.matches("](").count(), 2, "{once}");
    reach(&mut runtime, "pull-chat:c1");
    assert_eq!(words(&runtime), once);
    reach(&mut runtime, "pull-chat:t1");
    let twice = words(&runtime);
    assert_eq!(twice.matches("](").count(), 3, "{twice}");
}

#[test]
fn from_the_list_of_all_a_new_thread_takes_the_question() {
    let mut runtime = scene("pull-branch");
    assert!(runtime.find("pull-chat:c1").is_none());
    pick(&mut runtime, "pull-explain");
    let main = main_of(&runtime);
    assert!(main.page().is_none());
    assert!(main.new_draft().is_some());
    let asked = words(&runtime);
    assert!(asked.contains("Explain this pull request."), "{asked}");
}

#[test]
fn a_review_of_the_timeline_and_a_conversation_of_the_code_go_to_the_chat() {
    let mut said = talk_activity();
    let review = json!({"id": "r1", "kind": "review", "author": {"login": "oskar"},
        "reviewState": "APPROVED", "body": "Reads well.",
        "createdAt": "2026-12-21T13:00:00.000Z",
        "url": "https://github.com/Harbour/Lighthouse/pull/52#pullrequestreview-7"});
    // One of the conversations on a line is what that review posted.
    said["reviewThreads"][0]["comments"][0]["reviewUrl"] = review["url"].clone();
    said["reviewThreadsTruncated"] = false.into();
    if let Some(comments) = said["comments"].as_array_mut() {
        comments.push(review);
    }
    let mut runtime = beside_with(said);
    let main = runtime.state.main_mut().expect("the main screen");
    main.choose_pull_tab(Tab::Timeline);
    settle(&mut runtime);
    let before = words(&runtime);
    reach(&mut runtime, "pull-chat:r1");
    assert_eq!(
        words(&runtime).matches("](").count(),
        before.matches("](").count() + 2
    );
    // The review takes its link and its line comments along.
    let words = words(&runtime);
    let from = words.rfind("review-comment_").expect("a chip");
    let id: String = { words[from..].chars() }
        .take_while(|one| !matches!(one, ')' | '"' | ' '))
        .collect();
    let text = beside::talk(&runtime, |main| {
        main.line_comment(&id).map(|record| record.text.clone())
    });
    let text = text.unwrap_or_else(|| panic!("no record of {id} in {words}"));
    assert!(
        text.ends_with(
            "#pullrequestreview-7\n\nLine comments in this review:\n\n\
             mira on `src/lamp.rs` line 18: What if the disk is full?"
        ),
        "{text}"
    );
}
