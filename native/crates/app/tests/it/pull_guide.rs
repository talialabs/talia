//! The Guide tab of a pull request's page: asking for a review guide, waiting for it and the tour.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pull_code::Tab;
use talia_native::pull_guide_scenes::{failed, writing};
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native::{issues_scenes, pull_code_scenes, pull_guide_scenes};
use talia_native_client::{NOT_REACHED, Refusal};

use crate::beside;
use crate::pulls::{asked, press, says};
use crate::window::main_of;
use crate::{scene_timed, settle};

const READ: &str = "pullRequests.reviewGuide";
const WRITE: &str = "pullRequests.generateReviewGuide";

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn timed(name: &str) -> Runtime<App> {
    scene_timed(name, || talia_native::scenes::NOW + LATER.get())
}

fn pass(runtime: &mut Runtime<App>, time: i64) {
    LATER.set(LATER.get() + time);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn answered(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(150.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

fn typed(runtime: &mut Runtime<App>, letter: &str) {
    runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    settle(runtime);
}

fn refusal(tag: &str, text: &str) -> Refusal {
    Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    }
}

fn told(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let notices = main_of(runtime).notices_said().into_iter();
    notices
        .map(|(_, title, text)| (title, text.unwrap_or_default()))
        .collect()
}

#[test]
fn the_tab_is_there_only_where_the_server_has_guides() {
    let runtime = timed("pull-code");
    assert!(runtime.find("pull-tab-guide").is_none());
    let runtime = timed("pull-guide");
    assert!(runtime.find("pull-tab-guide").is_some());
}

#[test]
fn a_guide_is_asked_for_waited_for_and_shown() {
    let mut runtime = timed("pull-guide-none");
    assert!(says(&runtime, "No review guide yet"));
    reach(&mut runtime, "pull-guide-write");
    let wanted = json!({"projectId": "p1", "host": "github.com",
        "repository": "Harbour/Lighthouse", "number": 44});
    assert_eq!(asked(&runtime, WRITE), [wanted]);
    answered(&mut runtime, WRITE, Ok(writing()));
    assert!(says(&runtime, "Writing a review guide"));
    // A second press while it is written sends nothing.
    reach(&mut runtime, "pull-guide-write");
    assert_eq!(asked(&runtime, WRITE).len(), 1);
    let reads = asked(&runtime, READ).len();
    pass(&mut runtime, 5_000);
    assert_eq!(asked(&runtime, READ).len(), reads + 1);
    answered(&mut runtime, READ, Ok(pull_guide_scenes::answer()));
    assert!(says(&runtime, "The lamp keeps its state"));
    // On screen it says itself.
    assert!(told(&runtime).is_empty());
}

#[test]
fn a_run_that_ends_while_looking_elsewhere_is_said() {
    for (end, title) in [
        (pull_guide_scenes::answer(), "Review guide ready"),
        (failed(), "Review guide failed"),
    ] {
        let mut runtime = timed("pull-guide-none");
        reach(&mut runtime, "pull-guide-write");
        answered(&mut runtime, WRITE, Ok(writing()));
        reach(&mut runtime, "pull-tab-summary");
        pass(&mut runtime, 5_000);
        answered(&mut runtime, READ, Ok(end));
        assert_eq!(told(&runtime)[0].0, title);
        assert_eq!(main_of(&runtime).pull_tab(), Tab::Summary);
        press(&mut runtime, "notice-1/content/words/actions/action");
        assert_eq!(main_of(&runtime).pull_tab(), Tab::Guide);
    }
}

#[test]
fn a_failed_run_says_why_and_may_be_tried_again() {
    let mut runtime = timed("pull-guide-none");
    reach(&mut runtime, "pull-guide-write");
    answered(&mut runtime, WRITE, Ok(writing()));
    pass(&mut runtime, 5_000);
    answered(&mut runtime, READ, Ok(failed()));
    assert!(says(&runtime, "Could not write a review guide"));
    assert!(says(&runtime, "The model did not answer."));
    assert!(says(&runtime, "Try again"));
    reach(&mut runtime, "pull-guide-write");
    assert_eq!(asked(&runtime, WRITE).len(), 2);
}

#[test]
fn a_refused_run_and_a_lost_one_are_told_apart() {
    for (answer, title, words) in [
        (
            refusal(
                "PullRequestOperationError",
                "Review guides are switched off.",
            ),
            "Could not start a review guide",
            "#44",
        ),
        (
            refusal(NOT_REACHED, "The connection broke."),
            "No answer came; it may have been done",
            "look before asking again",
        ),
    ] {
        let mut runtime = timed("pull-guide-none");
        reach(&mut runtime, "pull-guide-write");
        answered(&mut runtime, WRITE, Err(answer));
        let (said, text) = told(&runtime).remove(0);
        assert_eq!(said, title);
        assert!(text.contains(words), "{text}");
        assert!(says(&runtime, "No review guide yet"));
    }
}

#[test]
fn an_older_guide_says_so_and_can_be_rewritten() {
    let mut runtime = timed("pull-guide-none");
    let mut older = pull_guide_scenes::answer();
    older["currentHeadSha"] = "def5678".into();
    reach(&mut runtime, "pull-tab-summary");
    reach(&mut runtime, "pull-tab-guide");
    answered(&mut runtime, READ, Ok(older));
    assert!(says(&runtime, "Written before the latest push."));
    reach(&mut runtime, "pull-guide-write");
    assert_eq!(asked(&runtime, WRITE).len(), 1);
}

#[test]
fn the_stops_quote_the_code_and_are_walked_to_the_review() {
    let mut runtime = timed("pull-guide");
    assert!(says(&runtime, "Stop 1 of 2"));
    assert!(says(&runtime, "0 of 2 read"));
    assert!(says(&runtime, "A risk to judge"));
    assert!(says(&runtime, "+   private on = this.read();"));
    assert!(says(&runtime, "A · src/lamp.ts:4 — Every change writes"));
    assert!(says(&runtime, "What if the write fails?"));
    reach(&mut runtime, "pull-stop-on");
    assert!(says(&runtime, "Stop 2 of 2"));
    assert!(says(&runtime, "1 of 2 read"));
    assert!(says(&runtime, "+ # The keeper"));
    reach(&mut runtime, "pull-stop-back");
    assert!(says(&runtime, "Stop 1 of 2"));
    typed(&mut runtime, "j");
    assert!(says(&runtime, "Stop 2 of 2"));
    typed(&mut runtime, "k");
    assert!(says(&runtime, "Stop 1 of 2"));
    reach(&mut runtime, "pull-stop:1");
    reach(&mut runtime, "pull-stop-finish");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Summary);
    reach(&mut runtime, "pull-tab-guide");
    assert!(says(&runtime, "2 of 2 read"));
}

#[test]
fn an_excerpt_opens_its_file_on_the_code_tab() {
    let mut runtime = timed("pull-guide");
    reach(&mut runtime, "pull-excerpt:0");
    assert_eq!(main_of(&runtime).pull_tab(), Tab::Code);
}

#[test]
fn until_the_diff_is_read_the_excerpts_say_so() {
    let mut runtime = timed("pull-guide-none");
    reach(&mut runtime, "pull-tab-summary");
    reach(&mut runtime, "pull-tab-guide");
    answered(&mut runtime, READ, Ok(pull_guide_scenes::answer()));
    assert!(says(&runtime, "Loading src/lamp.ts..."));
    let main = runtime.state.main_mut().expect("main");
    pull_code_scenes::answer(main);
    settle(&mut runtime);
    assert!(says(&runtime, "+   private on = this.read();"));
}

#[test]
fn without_the_right_to_operate_no_guide_is_offered() {
    let mut runtime = timed("pull-guide-none");
    let main = runtime.state.main_mut().expect("main");
    main.note_pull_session(&json!({"authenticated": true, "permissions": []}));
    settle(&mut runtime);
    assert!(says(&runtime, "No review guide yet"));
    assert!(runtime.find("pull-guide-write").is_none());
}

fn words(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, talia_native::app::Main::draft_words)
}

#[test]
fn a_question_of_a_stop_opens_a_thread_with_the_guide_beside_it() {
    let mut runtime = timed("pull-guide");
    assert!(says(&runtime, "Questions to consider"));
    reach(&mut runtime, "pull-question:0");
    let main = main_of(&runtime);
    assert!(main.page().is_none());
    assert!(main.new_draft().is_some());
    assert_eq!(main.pull_tab(), Tab::Guide);
    let asked = words(&runtime);
    assert!(asked.contains("pull-request-guide-stop"), "{asked}");
    assert_eq!(asked.matches("](").count(), 2, "{asked}");
    let said = told(&runtime);
    let added = "The question is in the composer. Read it over, then send.";
    assert!(said.iter().any(|(_, text)| text == added), "{said:?}");
}

#[test]
fn asking_about_a_stop_goes_into_the_thread_beside() {
    let mut runtime = timed("pull-fix");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull();
    main.refresh_pull();
    let mut config = main.settings.config().value().clone();
    config["settings"]["reviewGuidesEnabled"] = true.into();
    main.set_config(&config);
    for (method, answer) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", talk_detail()),
        ("pullRequests.activity", talk_activity()),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
    main.choose_pull_tab(Tab::Guide);
    issues_scenes::answer(main, READ, Ok(pull_guide_scenes::answer()));
    settle(&mut runtime);
    let thread = main_of(&runtime).thread_id().map(str::to_owned);
    reach(&mut runtime, "pull-stop-ask");
    assert_eq!(main_of(&runtime).thread_id().map(str::to_owned), thread);
    let asked = words(&runtime);
    assert!(asked.contains("pull-request-guide-stop"), "{asked}");
    let said = told(&runtime);
    let added = "The pull request is in the composer. Type your question, then send.";
    assert!(said.iter().any(|(_, text)| text == added), "{said:?}");
}
