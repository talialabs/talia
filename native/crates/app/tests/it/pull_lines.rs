//! Comments on lines from the Code tab: held for the review, sent with it, and only with it.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main};
use talia_native::pull_code_scenes::{self, comment_on};
use talia_native::{SIZE, issues_scenes, scenes};
use talia_native_client::pull_code::DIFF;
use talia_native_client::{NOT_REACHED, Refusal, Store};

use crate::changes::a_stuck_header_covers_the_lines;
use crate::diff_comments::plus;
use crate::environments_page::lost_on_removal;
use crate::pull_review::{reach, typed};
use crate::pulls::{asked, heard, press, says};
use crate::window::main_of;
use crate::{scene, scene_in, settle};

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
fn a_file_name_that_stays_at_the_top_of_the_code_tab_has_no_lines_drawn_through_it() {
    // Low enough for the few files of the scene to scroll.
    let mut runtime = scene_in("pull-code", (SIZE.0, 320.0), || scenes::NOW);
    a_stuck_header_covers_the_lines(&mut runtime, "pull-diff-files");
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
    press(&mut runtime, "pull-load");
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

/// As the reviewer who only finds out by sending it, and never leaves the Code tab.
#[test]
fn a_review_refused_for_new_commits_goes_from_the_code_tab_once_they_are_loaded() {
    let mut runtime = scene("pull-lines");
    press(&mut runtime, "pull-line-add");
    let before = held(&runtime);
    assert_eq!(before, ["src/lamp.ts:2", "src/lamp.ts:4-5"]);
    assert!(runtime.find("pull-load").is_none());
    press(&mut runtime, "pull-code-review-toggle");
    press(&mut runtime, "pull-send");
    let refused = Refusal {
        tag: "PullRequestOperationError".to_owned(),
        text: "The head is now def5678, not abc1234. Review the new commits first.".to_owned(),
    };
    answered(&mut runtime, "pullRequests.submitReview", Err(refused));
    pushed(&mut runtime, "def5678");
    assert_eq!(held(&runtime), before);
    assert!(says(
        &runtime,
        "A merge or review still applies to abc1234."
    ));

    press(&mut runtime, "pull-load");
    pushed(&mut runtime, "def5678");
    assert!(runtime.find("pull-load").is_none());
    assert_eq!(held(&runtime), before);
    press(&mut runtime, "pull-stale-accept");
    press(&mut runtime, "pull-send");
    let sent = asked(&runtime, "pullRequests.submitReview");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1]["expectedHeadSha"], "def5678");
    assert_eq!(sent[1]["comments"], sent[0]["comments"]);
    assert_eq!(sent[1]["comments"].as_array().map(Vec::len), Some(2));
    answered(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    assert!(held(&runtime).is_empty());
}

/// As in the web app, which has it above the tabs.
#[test]
fn new_commits_are_said_on_every_tab_of_the_page() {
    let mut runtime = scene("pull-lines");
    pushed(&mut runtime, "def5678");
    for tab in ["pull-tab-summary", "pull-tab-timeline", "pull-tab-code"] {
        press(&mut runtime, tab);
        assert!(runtime.find("pull-load").is_some(), "{tab}");
    }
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
    let main = runtime.state.main_mut().expect("the main screen");
    main.hold_pull_comment();
    settle(&mut runtime);
    press(&mut runtime, "pull-code-review-toggle");
    press(&mut runtime, "pull-send");
    answered(
        &mut runtime,
        "pullRequests.submitReview",
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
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
    // The other is still in doubt: its own yes before it goes again.
    assert!(main_of(&runtime).pull_review_held_back());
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

/// A review to a host that posts one by one, refused there.
fn refused_on_gitlab(activity: &Value) -> Runtime<App> {
    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    answer_page(main, &gitlab(), activity);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.hold_pull_comment();
    settle(&mut runtime);
    press(&mut runtime, "pull-code-review-toggle");
    press(&mut runtime, "pull-send");
    answered(
        &mut runtime,
        "pullRequests.submitReview",
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: "The second comment was refused.".to_owned(),
        }),
    );
    runtime
}

fn gitlab() -> Value {
    let mut detail = pull_code_scenes::lines_detail();
    detail["provider"] = "gitlab".into();
    detail["viewer"] = "ada".into();
    detail
}

/// The activity with a conversation of the person's own.
fn with_own(mut activity: Value, id: &str, side: &str, line: u32, body: &str) -> Value {
    let threads = activity["reviewThreads"].as_array_mut().expect("threads");
    threads.push(json!({
        "id": id, "path": "src/lamp.ts", "line": line, "side": side, "isResolved": false,
        "comments": [{"id": format!("{id}-1"), "author": {"login": "ada"}, "body": body,
            "createdAt": "2026-12-23T12:00:00.000Z"}],
    }));
    activity
}

fn read_again(runtime: &mut Runtime<App>, activity: &Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    answer_page(main, &gitlab(), activity);
    settle(runtime);
}

const FIRST: &str = "Reading in a field initialiser hides the failure.";
const SECOND: &str = "Should this wait for the write?";

#[test]
fn what_may_be_posted_goes_again_only_after_its_own_yes() {
    let mut activity = pull_code_scenes::lines_activity();
    activity["commentsTruncated"] = true.into();
    let mut runtime = refused_on_gitlab(&activity);
    // Not found, and not to be told: it stays, and the plain button stays off.
    read_again(&mut runtime, &with_own(activity, "t9", "right", 2, FIRST));
    assert_eq!(held(&runtime).len(), 2);
    assert!(says(&runtime, "2 pending comments may already be posted"));
    press(&mut runtime, "pull-send");
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 1);
    press(&mut runtime, "pull-stale-accept");
    press(&mut runtime, "pull-send");
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 2);

    // A second try that never left does not clear the first one's doubt, and the yes is spent.
    answered(
        &mut runtime,
        "pullRequests.submitReview",
        Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: talia_native_client::NOT_CONNECTED.to_owned(),
        }),
    );
    assert!(main_of(&runtime).pull_held().iter().all(|one| one.unsure));
    assert!(main_of(&runtime).pull_review_held_back());
}

#[test]
fn a_comment_that_stood_there_before_is_not_taken_for_the_one_sent() {
    let before = with_own(pull_code_scenes::lines_activity(), "t8", "right", 2, FIRST);
    let mut runtime = refused_on_gitlab(&before);
    read_again(&mut runtime, &before);
    assert_eq!(held(&runtime).len(), 2);

    // An unchanged line comes back on either side; what is taken out is said.
    let after = with_own(before, "t9", "left", 3, SECOND);
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    read_again(&mut runtime, &after);
    assert_eq!(held(&runtime), ["src/lamp.ts:2"]);
    let notices = main_of(&runtime).notices_said();
    let said = "Already posted, taken out of the pending review";
    assert!(notices.iter().any(|one| one.1 == said), "{notices:?}");
}

#[test]
fn nothing_is_dropped_while_on_its_way_and_the_doubt_is_on_the_disk() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_pull_drafts(store.clone(), "one".to_owned());
    main.refresh_pull();
    answer_page(main, &gitlab(), &pull_code_scenes::lines_activity());
    settle(&mut runtime);
    comment_on(
        runtime.state.main_mut().expect("the main screen"),
        2,
        2,
        FIRST,
    );
    let main = runtime.state.main_mut().expect("the main screen");
    main.hold_pull_comment();
    settle(&mut runtime);
    press(&mut runtime, "pull-code-review-toggle");
    press(&mut runtime, "pull-send");
    let kept = store.pull_drafts("one");
    let comments = &kept.values().next().expect("a draft").comments;
    assert!(comments[0].unsure && comments[0].known.is_some());

    let after = with_own(pull_code_scenes::lines_activity(), "t9", "right", 2, FIRST);
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    read_again(&mut runtime, &after);
    assert_eq!(held(&runtime).len(), 2);
    answered(
        &mut runtime,
        "pullRequests.submitReview",
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: "Refused.".to_owned(),
        }),
    );
    read_again(&mut runtime, &after);
    assert_eq!(held(&runtime).len(), 1);
}

#[test]
fn a_diff_is_read_past_what_the_server_keeps_and_loses_the_old_later_pages() {
    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull_code();
    answer_page(
        main,
        &pull_code_scenes::lines_detail(),
        &pull_code_scenes::lines_activity(),
    );
    settle(&mut runtime);
    // Not before the server has said that it dropped what it kept.
    let before = asked(&runtime, DIFF).len();
    heard(&mut runtime, "pullRequests.invalidate", Value::Null);
    assert_eq!(asked(&runtime, DIFF).len(), before + 1);
    heard(&mut runtime, DIFF, pull_code_scenes::page(Some("2")));
    press(&mut runtime, "pull-code-load");
    heard(&mut runtime, DIFF, pull_code_scenes::page(None));
    let withheld = |runtime: &Runtime<App>| {
        let code = main_of(runtime).pull_code().expect("the code tab");
        let mut files = code.files().iter();
        let file = files.find(|file| file.path == "pnpm-lock.yaml");
        file.expect("the file").patch.hunks.is_empty()
    };
    assert!(withheld(&runtime));
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_withheld("pnpm-lock.yaml");
    heard(
        &mut runtime,
        DIFF,
        json!({"patch": "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n--- a/pnpm-lock.yaml\n\
                +++ b/pnpm-lock.yaml\n@@ -1 +1 @@\n-a\n+b\n",
            "truncated": false, "nextCursor": null}),
    );
    assert!(!withheld(&runtime));

    // A push that leaves the first page as it was.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut detail = pull_code_scenes::lines_detail();
    detail["headSha"] = "def5678".into();
    main.refresh_pull();
    answer_page(main, &detail, &pull_code_scenes::lines_activity());
    settle(&mut runtime);
    heard(&mut runtime, "pullRequests.invalidate", Value::Null);
    heard(&mut runtime, DIFF, pull_code_scenes::page(Some("2")));
    let code = main_of(&runtime).pull_code().expect("the code tab");
    assert_eq!(code.next_cursor(), Some("2"));
    assert!(withheld(&runtime));
}

#[test]
fn after_a_refusal_the_yes_waits_for_the_conversations_to_be_read_again() {
    let mut runtime = refused_on_gitlab(&pull_code_scenes::lines_activity());
    assert!(main_of(&runtime).pull_looking());
    press(&mut runtime, "pull-stale-accept");
    assert!(!main_of(&runtime).pull_stale_accepted());
    press(&mut runtime, "pull-send");
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 1);
    press(&mut runtime, "pull-stale-read");
    read_again(&mut runtime, &pull_code_scenes::lines_activity());
    assert!(!main_of(&runtime).pull_looking());
    press(&mut runtime, "pull-stale-accept");
    press(&mut runtime, "pull-send");
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 2);
}

#[test]
fn a_summary_that_may_be_posted_asks_again_also_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let written = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.load_pull_drafts(store.clone(), "one".to_owned());
        main.refresh_pull();
        answer_page(main, &gitlab(), &pull_code_scenes::lines_activity());
        settle(runtime);
    };
    let mut runtime = scene("pull-lines");
    written(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.hold_pull_comment();
    settle(&mut runtime);
    press(&mut runtime, "pull-code-review-toggle");
    runtime.click("pull-draft");
    for letter in "Good".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    press(&mut runtime, "pull-send");
    let kept = store.pull_drafts("one");
    assert!(kept.values().next().expect("a draft").summary_unsure);

    let mut runtime = scene("pull-lines");
    written(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.pull_review_held_back());
}

#[test]
fn a_file_is_not_read_by_itself_before_the_server_dropped_what_it_kept() {
    let mut runtime = scene("pull-lines");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut detail = pull_code_scenes::lines_detail();
    detail["headSha"] = "def5678".into();
    main.refresh_pull();
    answer_page(main, &detail, &pull_code_scenes::lines_activity());
    settle(&mut runtime);
    answered(
        &mut runtime,
        "pullRequests.invalidate",
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: "No.".to_owned(),
        }),
    );
    let before = asked(&runtime, DIFF).len();
    let forgotten = asked(&runtime, "pullRequests.invalidate").len();
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_withheld("pnpm-lock.yaml");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, DIFF).len(), before);
    assert_eq!(
        asked(&runtime, "pullRequests.invalidate").len(),
        forgotten + 1
    );
}

#[test]
fn what_is_written_beside_lines_is_added_for_the_agent_with_them() {
    let mut runtime = scene("pull-lines");
    runtime.click("pull-line-comment");
    runtime.key(KeyEvent::from(Key::Text(" Déjà vu 🙂".to_owned())));
    settle(&mut runtime);
    let written = main_of(&runtime)
        .pull_writing()
        .map(|writing| writing.text.text.trim().to_owned())
        .expect("a comment being written");
    assert!(written.contains("Déjà vu 🙂"), "{written}");
    press(&mut runtime, "pull-line-agent");
    // A thread has the words and both chips; nothing is sent to the host.
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    assert!(asked(&runtime, "pullRequests.submitReview").is_empty());
    let words = crate::beside::talk(&runtime, Main::draft_words);
    assert!(words.starts_with(&written), "{words}");
    assert_eq!(words.matches("](").count(), 2, "{words}");
}

/// The diff makes its rows anew as they are scrolled to, and a field opened there before must not
/// take the keyboard again: what was being typed under the diff would go into it.
#[test]
fn a_field_scrolled_back_into_the_diff_does_not_take_the_words_from_another() {
    // So low that the review under the diff leaves the diff a few lines.
    let mut runtime = scene_in("pull-lines", (SIZE.0, 560.0), || scenes::NOW);
    let words = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let line = main
            .pull_writing()
            .expect("a line comment")
            .text
            .text
            .clone();
        (line, main.pull_draft().text.clone())
    };
    press(&mut runtime, "pull-code-review-toggle");
    assert!(
        runtime.find("pull-line-comment").is_none(),
        "still in sight"
    );
    typed(&mut runtime, "pull-draft", "first ");
    let (line, draft) = words(&runtime);
    assert_eq!(draft, "first ");

    for _ in 0..3 {
        let (x, middle) = runtime.find("pull-diff").expect("the diff");
        runtime.wheel(x, middle, -600.0);
        settle(&mut runtime);
        if runtime.find("pull-line-comment").is_some() {
            break;
        }
    }
    assert!(runtime.find("pull-line-comment").is_some(), "not in sight");
    for letter in "second".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert_eq!(words(&runtime), (line, "first second".to_owned()));
}

#[test]
fn a_comment_added_to_the_review_is_not_back_in_its_box_after_the_tab() {
    let mut runtime = with_one();
    reach(&mut runtime, "viewed:src/lamp.ts");
    reach(&mut runtime, "viewed:src/lamp.ts");
    plus(&mut runtime, "light() { this.on = true; }");
    for letter in "Once.".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    reach(&mut runtime, "pull-line-add");
    assert!(
        runtime.find("pull-line-comment").is_none(),
        "the box closed"
    );
    assert_eq!(held(&runtime).len(), 2);
    reach(&mut runtime, "pull-tab-summary");
    reach(&mut runtime, "pull-tab-code");
    assert!(
        main_of(&runtime).pull_writing().is_none(),
        "nothing written"
    );
    assert!(
        runtime.find("pull-line-comment").is_none(),
        "the box is back"
    );
}

/// Removing the server takes a comment being typed on a line of the diff with it.
#[test]
fn the_question_about_removal_names_a_comment_typed_on_a_pull_request() {
    // The scene has one that is being written.
    let mut runtime = scene("pull-lines");
    let loses = lost_on_removal(&mut runtime);
    assert!(loses.contains("1 unfinished line comment"), "{loses}");
}
