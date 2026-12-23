//! Comments on lines from the Code tab: held for the review, sent with it, and only with it.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main};
use talia_native::pull_code_scenes::{self, comment_on};
use talia_native::{issues_scenes, scenes};
use talia_native_client::{NOT_REACHED, Refusal, Store};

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

/// Answers a read of the page that was asked past what the server keeps.
fn answer_page(main: &mut Main, detail: &Value, activity: &Value) {
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    scenes::answer_pull(main, detail, activity);
}

/// The page read again with a new head, and its diff.
fn pushed(runtime: &mut Runtime<App>, head: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut detail = pull_code_scenes::lines_detail();
    detail["headSha"] = head.into();
    detail["updatedAt"] = "2026-12-23T12:00:00.000Z".into();
    main.refresh_pull();
    answer_page(main, &detail, &pull_code_scenes::lines_activity());
    // The new diff is asked for once the page has been read.
    settle(runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    pull_code_scenes::answer(main);
    settle(runtime);
}

#[test]
fn a_comment_does_not_move_to_the_lines_of_a_push_and_goes_only_after_a_yes() {
    let mut runtime = scene("pull-lines");
    pushed(&mut runtime, "def5678");
    // Both stand above the diff now, with their places, and the new one keeps its words.
    press(&mut runtime, "pull-orphans-toggle");
    assert!(says(&runtime, "Pending · src/lamp.ts:2"));
    assert!(says(&runtime, "src/lamp.ts:4-5"));
    let words = main_of(&runtime)
        .pull_writing()
        .map(|one| one.text.text.clone());
    assert_eq!(words.as_deref(), Some("Should this wait for the write?"));
    press(&mut runtime, "pull-line-add");
    assert_eq!(held(&runtime).len(), 2);

    // Until the new commits are taken, the review is of the commits they were written on.
    assert!(main_of(&runtime).pull_stale().is_empty());
    press(&mut runtime, "pull-tab-summary");
    press(&mut runtime, "pull-load");
    press(&mut runtime, "pull-tab-code");
    assert!(says(
        &runtime,
        "Pending · src/lamp.ts:2 · written on abc1234"
    ));
    press(&mut runtime, "pull-code-review-toggle");
    assert!(says(
        &runtime,
        "2 pending comments were written on abc1234."
    ));
    press(&mut runtime, "pull-send");
    assert!(asked(&runtime, "pullRequests.submitReview").is_empty());

    press(&mut runtime, "pull-stale-accept");
    press(&mut runtime, "pull-send");
    let sent = asked(&runtime, "pullRequests.submitReview");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["expectedHeadSha"], "def5678");
}

#[test]
fn after_a_restart_on_a_new_head_a_held_comment_says_where_it_was_written() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = || Store::new(folder.path().to_owned());
    let mut runtime = with_one();
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_pull_drafts(store(), "one".to_owned());
    // The one already held is written with the next change.
    comment_on(main, 4, 4, "And this one.");
    main.hold_pull_comment();
    settle(&mut runtime);
    let kept = store().pull_drafts("one");
    let comments = &kept.values().next().expect("a draft").comments;
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].head.as_deref(), Some("abc1234"));

    // A file from before the field: unknown, which also waits for a yes.
    let mut old = kept.clone();
    for draft in old.values_mut() {
        draft.comments[1].head = None;
    }
    store().keep_pull_drafts("one", &old).expect("written");
    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_pull_drafts(store(), "one".to_owned());
    pushed(&mut runtime, "def5678");
    press(&mut runtime, "pull-orphans-toggle");
    assert!(says(&runtime, "written on an unknown commit"));
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.pull_review_held_back());
}

#[test]
fn after_a_refusal_of_a_host_that_posts_one_by_one_what_is_there_is_taken_out() {
    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut detail = pull_code_scenes::lines_detail();
    detail["provider"] = "gitlab".into();
    detail["viewer"] = "ada".into();
    main.refresh_pull();
    answer_page(main, &detail, &pull_code_scenes::lines_activity());
    settle(&mut runtime);
    press(&mut runtime, "pull-line-add");
    press(&mut runtime, "pull-code-review-toggle");
    press(&mut runtime, "pull-send");
    answered(
        &mut runtime,
        "pullRequests.submitReview",
        Err(Refusal {
            tag: "PullRequestError".to_owned(),
            text: "The second comment was refused.".to_owned(),
        }),
    );
    let notices = main_of(&runtime).notices_said();
    let said = "Part of the review may have been posted";
    assert!(notices.iter().any(|one| one.1 == said), "{notices:?}");
    // Not again before it has been looked at.
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.pull_review_held_back());

    let mut activity = pull_code_scenes::lines_activity();
    let first = main.pull_held()[0].clone();
    activity["reviewThreads"]
        .as_array_mut()
        .expect("threads")
        .push(json!({
            "id": "t9", "path": "src/lamp.ts", "line": 2, "side": "right", "isResolved": false,
            "comments": [{"id": "t9-1", "author": {"login": "ada"}, "body": first.body,
                "createdAt": "2026-12-23T12:00:00.000Z"}],
        }));
    answer_page(main, &detail, &activity);
    settle(&mut runtime);
    assert_eq!(held(&runtime), ["src/lamp.ts:4-5"]);
    assert!(!main_of(&runtime).pull_review_held_back());
}

#[test]
fn going_to_another_pull_request_and_back_marks_the_lines_again() {
    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    let groups = main.pulls.groups();
    let entries: Vec<_> = { groups.iter() }
        .flat_map(|group| group.entries.clone())
        .collect();
    let of = |number| entries.iter().find(|one| one.number == number).cloned();
    let (here, there) = (
        of(44).expect("44"),
        entries.iter().find(|one| one.number != 44),
    );
    main.select_pull(there.expect("another"));
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.select_pull(&here);
    settle(&mut runtime);
    assert!(says(&runtime, "Pending"));
    assert!(says(&runtime, "What if this throws?"));
}
