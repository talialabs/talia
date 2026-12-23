//! Comments on lines from the Code tab: held for the review, sent with it, and only with it.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::issues_scenes;
use talia_native::pull_code_scenes::comment_on;
use talia_native_client::{NOT_REACHED, Refusal};

use crate::pulls::{asked, press, says};
use crate::window::main_of;
use crate::{scene, settle};

fn answered(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

fn held(runtime: &Runtime<App>) -> Vec<String> {
    let held = main_of(runtime).pull_held().iter();
    held.map(|one| one.place()).collect()
}

/// The Code tab with one comment held.
fn with_one() -> Runtime<App> {
    let mut runtime = scene("pull-lines");
    press(&mut runtime, "pull-line-cancel");
    runtime
}

#[test]
fn a_line_comment_waits_for_the_review_and_goes_with_it() {
    let mut runtime = scene("pull-lines");
    assert_eq!(held(&runtime), ["src/lamp.ts:2"]);
    assert!(says(&runtime, "Pending"));
    press(&mut runtime, "pull-line-add");
    assert_eq!(held(&runtime), ["src/lamp.ts:2", "src/lamp.ts:4-5"]);
    assert!(asked(&runtime, "pullRequests.submitReview").is_empty());
    assert!(asked(&runtime, "pullRequests.comment").is_empty());

    // A comment review needs no summary once lines wait.
    press(&mut runtime, "pull-code-review-toggle");
    press(&mut runtime, "pull-send");
    let sent = asked(&runtime, "pullRequests.submitReview");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["verdict"], "comment");
    assert_eq!(sent[0]["expectedHeadSha"], "abc1234");
    assert_eq!(
        sent[0]["comments"],
        json!([
            {"path": "src/lamp.ts", "position": {"kind": "added", "newLine": 2},
                "body": "Reading in a field initialiser hides the failure."},
            {"path": "src/lamp.ts", "position": {"kind": "context", "oldLine": 3, "newLine": 5,
                "side": "right"}, "startPosition": {"kind": "added", "newLine": 4},
                "body": "Should this wait for the write?"},
        ])
    );
    answered(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    assert!(held(&runtime).is_empty());
}

#[test]
fn what_is_held_stays_where_no_answer_came_and_nothing_is_sent_again() {
    let mut runtime = with_one();
    press(&mut runtime, "pull-code-review-toggle");
    press(&mut runtime, "pull-send");
    answered(
        &mut runtime,
        "pullRequests.submitReview",
        Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke.".to_owned(),
        }),
    );
    assert_eq!(held(&runtime), ["src/lamp.ts:2"]);
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 1);
    let notices = main_of(&runtime).notices_said();
    let said = "No answer came; it may have been done";
    assert!(notices.iter().any(|one| one.1 == said), "{notices:?}");
}

#[test]
fn only_the_command_key_with_return_adds_a_comment_and_nothing_adds_an_empty_one() {
    let mut runtime = scene("pull-lines");
    runtime.click("pull-line-comment");
    let returns = |runtime: &mut Runtime<App>, mods| {
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods,
        });
        settle(runtime);
    };
    returns(&mut runtime, Mods::default());
    assert_eq!(held(&runtime).len(), 1);
    returns(
        &mut runtime,
        Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            ..Mods::default()
        },
    );
    assert_eq!(held(&runtime).len(), 2);

    let main = runtime.state.main_mut().expect("the main screen");
    comment_on(main, 1, 1, "   ");
    main.hold_pull_comment();
    assert_eq!(main_of(&runtime).pull_held().len(), 2);
}

#[test]
fn held_comments_can_be_taken_out_and_conversations_off_the_diff_are_listed() {
    let mut runtime = with_one();
    assert!(says(&runtime, "Conversations not on the current diff, 1"));
    assert!(says(&runtime, "What if this throws?"));
    press(&mut runtime, "pull-orphans-toggle");
    assert!(says(&runtime, "Is this still used?"));
    press(&mut runtime, "pull-held-delete:held-1");
    assert!(held(&runtime).is_empty());
}

#[test]
fn a_commit_and_a_host_without_line_comments_take_none() {
    let mut runtime = scene("pull-code");
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(!main.pull_takes_lines());
    comment_on(main, 2, 2, "Not here");
    assert!(main.pull_writing().is_none());

    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.pull_takes_lines());
    main.choose_pull_commit(Some("1111111aaaa".to_owned()));
    assert!(!main.pull_takes_lines());
    settle(&mut runtime);
}
