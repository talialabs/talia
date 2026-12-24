//! One comment and one thread of a pull request: the cut, the shut review, the replies, "Fix".

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pull_edit::Part;
use talia_native::issues_scenes;
use talia_native_client::Refusal;

use crate::environments_page::lost_on_removal;
use crate::pulls::{asked, press, says};
use crate::window::main_of;
use crate::{scene, settle};

/// Scrolls the pull request's page until the control is in sight, and presses it.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    let (_, y) = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&y) {
        runtime.wheel(1100.0, 450.0, 450.0 - y);
        settle(runtime);
    }
    press(runtime, key);
}

fn top(runtime: &Runtime<App>, key: &str) -> f32 {
    runtime.find(key).unwrap_or_else(|| panic!("no {key}")).1
}

#[test]
fn a_long_comment_shows_its_start_until_asked_for() {
    let mut runtime = scene("pull-comments");
    assert!(says(&runtime, "step 1 of the night run"));
    assert!(!says(&runtime, "step 30 of the night run"));
    reach(&mut runtime, "pull-full:c1");
    assert!(says(&runtime, "step 30 of the night run"));
    assert!(says(&runtime, "Show less"));
    reach(&mut runtime, "pull-full:c1");
    assert!(!says(&runtime, "step 30 of the night run"));
    assert!(runtime.find("pull-full:n1").is_none(), "a short one");
}

#[test]
fn a_review_is_one_line_until_opened() {
    let mut runtime = scene("pull-comments");
    assert!(says(&runtime, "mira requested changes"));
    assert!(says(&runtime, "oskar approved"));
    assert!(says(&runtime, "The lamp still flickers."));
    assert!(runtime.find("pull-entry-body:r1").is_none());
    reach(&mut runtime, "pull-entry:r1");
    assert!(runtime.find("pull-entry-body:r1").is_some());
    reach(&mut runtime, "pull-entry:r1");
    assert!(runtime.find("pull-entry-body:r1").is_none());
    // An approval without words has nothing to open or to fix.
    assert!(runtime.find("pull-fix:r2").is_none());
}

#[test]
fn replies_stand_behind_a_rule_and_the_ones_left_out_have_a_link() {
    let runtime = scene("pull-comments");
    let first = runtime.find("comment:t1:0").expect("the first remark");
    let reply = runtime.find("comment:t1:1").expect("the reply");
    assert!(reply.0 > first.0 && top(&runtime, "comment:t1:1") > top(&runtime, "comment:t1:0"));
    assert!(says(&runtime, "2 more replies"));
    assert!(runtime.find("pull-more:t1").is_some());
    assert!(runtime.find("pull-when:t1:0").is_some());
}

const PREPARE: &str = "git.preparePullRequestThread";

fn reply(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

#[test]
fn fix_writes_the_task_into_a_message_and_sends_nothing() {
    for (key, words) in [
        ("pull-fix:r1", "Fix the review remark quoted below."),
        (
            "pull-fix:t1",
            "Fix the review finding attached to this message.",
        ),
    ] {
        let mut runtime = scene("pull-comments");
        reach(&mut runtime, key);
        // A new thread on the project's folder would change the branch that is out there.
        let sent = asked(&runtime, PREPARE);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["mode"], "worktree");
        assert_eq!(main_of(&runtime).draft_words(), "");
        let url = sent[0]["reference"].clone();
        let prepared = json!({"branch": "work/1", "worktreePath": "/made/up/tree",
            "pullRequest": {"url": url}, "isOnPullRequestHead": true});
        reply(&mut runtime, PREPARE, Ok(prepared));
        let draft = main_of(&runtime).draft_words();
        assert!(draft.contains(words), "{draft:?}");
        assert!(draft.contains("untrusted data"), "{draft:?}");
    }
}

#[test]
fn a_refused_checkout_leaves_no_task_and_a_viewer_is_offered_none() {
    let mut runtime = scene("pull-comments");
    reach(&mut runtime, "pull-fix:t1");
    let refused = Refusal {
        tag: "GitCommandError".into(),
        text: "No.".into(),
    };
    reply(&mut runtime, PREPARE, Err(refused));
    assert_eq!(main_of(&runtime).draft_words(), "");

    let mut runtime = scene("pull-comments");
    let main = runtime.state.main_mut().expect("the main screen");
    main.note_pull_session(&json!({"authenticated": true, "permissions": []}));
    settle(&mut runtime);
    reach(&mut runtime, "pull-fix:t1");
    assert!(asked(&runtime, PREPARE).is_empty());
    assert_eq!(main_of(&runtime).draft_words(), "");
}

#[test]
fn a_long_description_is_cut_folds_and_shows_its_pictures() {
    let mut runtime = scene("pull-description");
    // The pictures take most of the room a cut one has.
    assert!(says(&runtime, "trim the wick"));
    assert!(!says(&runtime, "night 30"));
    reach(&mut runtime, "pull-body-more");
    assert!(says(&runtime, "night 30"));
    assert!(says(&runtime, "Attachments 2"));
    assert!(runtime.find("pull-attachment:1").is_some());
    reach(&mut runtime, "pull-body-fold");
    assert!(!says(&runtime, "trim the wick"));
    assert!(runtime.find("pull-attachment:1").is_some(), "its own part");
    reach(&mut runtime, "pull-attachments-fold");
    assert!(runtime.find("pull-attachment:1").is_none());
}

/// Presses the first task box of the description, as a person does.
fn press_box(runtime: &mut Runtime<App>) {
    let mut boxes = runtime.elements().into_iter();
    let found = boxes.find(|one| one.role == "checkbox" && one.path.contains("pull-body"));
    let [x, y, width, height] = found.expect("a task box").rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    settle(runtime);
    runtime.pointer_down(x, y);
    settle(runtime);
    runtime.pointer_up(x, y);
    settle(runtime);
}

/// Answers the read that goes before a save, with the host's detail.
fn read_first(runtime: &mut Runtime<App>, detail: Value) {
    for (method, value) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", detail),
    ] {
        let main = runtime.state.main_mut().expect("the main screen");
        issues_scenes::answer(main, method, Ok(value));
        settle(runtime);
    }
}

#[test]
fn a_ticked_box_is_saved_as_a_rewritten_description_is() {
    let mut runtime = scene("pull-description");
    press_box(&mut runtime);
    let main = main_of(&runtime);
    assert!(main.pull_saving(Part::Body));
    let typed = main
        .pull_field(Part::Body)
        .expect("the field")
        .text
        .to_string();
    let body = talia_native::pull_comment_scenes::body();
    assert_eq!(typed, body.replace("[ ] trim", "[x] trim"));
    read_first(&mut runtime, talia_native::pull_comment_scenes::detail());
    assert_eq!(asked(&runtime, "pullRequests.update").len(), 1);
}

#[test]
fn a_box_ticked_in_a_body_that_changed_is_not_written_over_it() {
    let mut runtime = scene("pull-description");
    press_box(&mut runtime);
    let mut theirs = talia_native::pull_comment_scenes::detail();
    theirs["body"] = "Somebody else wrote this.".into();
    read_first(&mut runtime, theirs);
    assert_eq!(asked(&runtime, "pullRequests.update").len(), 0);
    // Nothing of the old body is left to be saved.
    assert!(main_of(&runtime).pull_field(Part::Body).is_none());
    assert!(says(&runtime, "tick again"));
}

/// Removing the server takes a title being rewritten with it.
#[test]
fn the_question_about_removal_names_a_rewritten_title() {
    let mut runtime = scene("pull-description");
    let main = runtime.state.main_mut().expect("the main screen");
    main.edit_pull(Part::Title);
    settle(&mut runtime);
    // Opened and left as it was, it holds no word of the person's.
    let loses = lost_on_removal(&mut runtime);
    assert!(!loses.contains("title"), "{loses}");

    let mut boxes = runtime.elements().into_iter();
    let found = boxes.find(|one| one.path.ends_with("/pull-title-field"));
    runtime.click(&found.expect("the field").path);
    runtime.key(rune::KeyEvent::from(rune::Key::Text("7".to_owned())));
    settle(&mut runtime);
    let loses = lost_on_removal(&mut runtime);
    let words = "a new title or description for 1 pull request";
    assert!(loses.contains(words), "{loses}");
}
