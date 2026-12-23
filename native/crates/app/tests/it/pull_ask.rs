//! From a pull request's page into a thread.

use rune::Runtime;
use talia_native::app::App;
use talia_native::issues_scenes;
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native::scenes::NOW;

use crate::beside;
use crate::pulls::press;
use crate::window::main_of;
use crate::{scene_timed, settle};

fn scene(name: &str) -> Runtime<App> {
    scene_timed(name, || NOW)
}

fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

/// A thread with its pull request open beside it, a comment and all.
fn beside() -> Runtime<App> {
    let mut runtime = scene("pull-fix");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull();
    // The card read it already, with nothing said on it.
    main.refresh_pull();
    for (method, answer) in [
        ("pullRequests.invalidate", serde_json::Value::Null),
        ("pullRequests.detail", talk_detail()),
        ("pullRequests.activity", talk_activity()),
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
    reach(&mut runtime, "pull-ask-question");
    let asked = words(&runtime);
    assert!(
        asked.contains("pull-request-context") && asked.contains("#52"),
        "{asked}"
    );
    reach(&mut runtime, "pull-explain");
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
    reach(&mut runtime, "pull-explain");
    let main = main_of(&runtime);
    assert!(main.page().is_none());
    assert!(main.new_draft().is_some());
    let asked = words(&runtime);
    assert!(asked.contains("Explain this pull request."), "{asked}");
}

#[test]
fn check_out_opens_the_dialog_with_the_address() {
    let mut runtime = scene("pull-branch");
    reach(&mut runtime, "pull-checkout");
    let main = main_of(&runtime);
    assert!(main.new_draft().is_some());
    let dialog = main.starts.pulls.dialog.as_ref().expect("the dialog");
    assert!(
        dialog.field.text.ends_with("/pull/44"),
        "{}",
        dialog.field.text
    );
}
