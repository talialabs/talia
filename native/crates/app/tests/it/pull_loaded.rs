//! The comments of a long thread that were asked for: they stay through a new read, can be
//! rewritten, and what is being written of them outlives the app.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::issues_scenes;
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal, Store};

use crate::pull_review::{reach, typed};
use crate::pulls::{asked, says};
use crate::window::main_of;
use crate::{scene, settle};

const MORE: &str = "pullRequests.threadComments";
const UPDATE: &str = "pullRequests.updateComment";
const GONE: &str = "pull-comment-gone";

/// The first page of a thread that has `count` comments.
fn long(count: u64) -> Value {
    let mut activity = talk_activity();
    activity["reviewThreads"][0]["commentCount"] = count.into();
    activity["reviewThreads"][0]["nextCommentsCursor"] = "c-1".into();
    activity
}

fn rest() -> Value {
    json!({"comments": [{"id": "n1b", "author": {"login": "mira"}, "canEdit": true,
        "body": "The lamp goes dark.", "createdAt": "2026-12-21T12:05:00.000Z"}],
        "nextCursor": null})
}

fn answered(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, Ok(value));
    settle(runtime);
}

/// What the host is read for after something was written on it.
fn read_again(runtime: &mut Runtime<App>, activity: Value) {
    answered(runtime, "pullRequests.invalidate", Value::Null);
    answered(runtime, "pullRequests.detail", talk_detail());
    answered(runtime, "pullRequests.activity", activity);
}

fn refresh(runtime: &mut Runtime<App>, activity: Value) {
    runtime.state.main_mut().expect("main").refresh_pull();
    settle(runtime);
    read_again(runtime, activity);
}

/// The second comment was asked for and is being rewritten.
fn rewriting() -> Runtime<App> {
    let mut runtime = scene("pull-talk");
    refresh(&mut runtime, long(2));
    reach(&mut runtime, "pull-more:t1");
    answered(&mut runtime, MORE, rest());
    reach(&mut runtime, "pull-edit:n1b");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    runtime
}

fn words(runtime: &Runtime<App>) -> String {
    let rewriting = main_of(runtime).pull_rewriting();
    rewriting.expect("a field").1.text.to_string()
}

/// Save pressed, and the first page read: the comment is not on it.
fn save(runtime: &mut Runtime<App>) {
    reach(runtime, "pull-comment-save");
    answered(runtime, "pullRequests.invalidate", Value::Null);
    answered(runtime, "pullRequests.activity", long(2));
}

#[test]
fn a_comment_of_a_later_page_is_saved_and_stays_with_its_new_words() {
    let mut runtime = rewriting();
    let written = words(&runtime);
    save(&mut runtime);
    let asked_for = asked(&runtime, MORE);
    let last = asked_for.last().expect("the page asked for again");
    assert_eq!(
        (&last["threadId"], &last["cursor"]),
        (&json!("t1"), &json!("c-1"))
    );
    assert!(asked(&runtime, UPDATE).is_empty());
    answered(&mut runtime, MORE, rest());
    let sent = asked(&runtime, UPDATE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["commentId"], "n1b");
    assert_eq!(sent[0]["body"], written.as_str());

    answered(&mut runtime, UPDATE, Value::Null);
    read_again(&mut runtime, long(2));
    assert!(says(&runtime, "Mine."));
    assert!(runtime.find(GONE).is_none());
    assert!(runtime.find("pull-more:t1").is_none());
    assert!(main_of(&runtime).pull_rewriting().is_none());
}

#[test]
fn a_new_read_keeps_the_loaded_comments_and_the_open_edit() {
    let mut runtime = rewriting();
    reach(&mut runtime, "reaction::rocket");
    answered(&mut runtime, "pullRequests.setReaction", Value::Null);
    read_again(&mut runtime, long(2));
    // The field is still on the loaded comment.
    assert!(runtime.find("pull-comment-edit").is_some());
    assert!(runtime.find(GONE).is_none());
    assert!(words(&runtime).contains("Mine."));
    // More have come since: they are offered again.
    refresh(&mut runtime, long(3));
    assert!(runtime.find("pull-more:t1").is_some());
    assert!(words(&runtime).contains("Mine."));
}

#[test]
fn a_reaction_to_a_loaded_comment_is_still_there_after_the_read() {
    let mut runtime = rewriting();
    let page = main_of(&runtime).pull_key().expect("a page");
    let main = runtime.state.main_mut().expect("main");
    main.react_to_pull(&page, "n1b", "heart", true);
    settle(&mut runtime);
    answered(&mut runtime, "pullRequests.setReaction", Value::Null);
    read_again(&mut runtime, long(2));
    let talk = main_of(&runtime)
        .pull_page()
        .and_then(|page| page.talk.as_ref());
    let thread = talk.and_then(|talk| talia_native_client::pull_talk::thread_of(talk, "n1b"));
    let one = thread.and_then(|thread| thread.comments.iter().find(|one| one.id == "n1b"));
    let reactions = &one.expect("the comment").reactions;
    assert_eq!(reactions.len(), 1);
    assert!(reactions[0].viewer_has_reacted);
}

#[test]
fn a_comment_that_is_gone_from_a_thread_read_to_its_end_keeps_its_words_apart() {
    let mut runtime = rewriting();
    save(&mut runtime);
    answered(
        &mut runtime,
        MORE,
        json!({"comments": [], "nextCursor": null}),
    );
    assert!(asked(&runtime, UPDATE).is_empty());
    let said = main_of(&runtime).notices_said();
    let (_, _, why) = said.first().expect("a notice");
    assert!(why.as_deref().unwrap_or_default().contains("was not found"));
    read_again(&mut runtime, talk_activity());
    assert!(runtime.find(GONE).is_some());
    let (_, field) = main_of(&runtime).pull_rewrite_gone().expect("the words");
    assert!(field.text.contains("Mine."));
}

#[test]
fn a_reply_and_an_edit_in_progress_come_back_after_a_quit() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let load = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.load_pull_drafts(store.clone(), "env".to_owned());
        settle(runtime);
    };
    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    refresh(&mut runtime, long(2));
    reach(&mut runtime, "pull-more:t1");
    answered(&mut runtime, MORE, rest());
    reach(&mut runtime, "pull-edit:n1b");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    reach(&mut runtime, "pull-reply:t1");
    typed(&mut runtime, "pull-reply", "Half");
    let written = words(&runtime);
    drop(runtime);

    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    let before = asked(&runtime, MORE).len();
    refresh(&mut runtime, long(2));
    // Its thread is read on until the comment is there, unasked; meanwhile it is not "gone".
    assert_eq!(asked(&runtime, MORE).len(), before + 1);
    assert!(runtime.find(GONE).is_none());
    answered(&mut runtime, MORE, rest());
    assert_eq!(words(&runtime), written);
    assert!(runtime.find("pull-comment-edit").is_some());
    assert_eq!(main_of(&runtime).pull_reply().text, "Half");
    assert!(runtime.find("pull-reply").is_some());
}

#[test]
fn newer_words_found_on_the_host_are_shown_again_after_a_quit() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let load = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.load_pull_drafts(store.clone(), "env".to_owned());
        settle(runtime);
    };
    let mut theirs = talk_activity();
    theirs["comments"][0]["body"] = "Theirs.".into();
    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    reach(&mut runtime, "pull-edit:c1");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    reach(&mut runtime, "pull-comment-save");
    answered(&mut runtime, "pullRequests.invalidate", Value::Null);
    answered(&mut runtime, "pullRequests.activity", theirs.clone());
    drop(runtime);

    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    refresh(&mut runtime, theirs);
    assert_eq!(main_of(&runtime).pull_rewrite_changed(), Some("Theirs."));
}

fn kept(store: &Store, runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_pull_drafts(store.clone(), "env".to_owned());
    settle(runtime);
}

#[test]
fn a_host_whose_places_go_round_is_not_asked_for_ever() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let mut runtime = scene("pull-talk");
    kept(&store, &mut runtime);
    refresh(&mut runtime, long(2));
    reach(&mut runtime, "pull-more:t1");
    answered(&mut runtime, MORE, rest());
    reach(&mut runtime, "pull-edit:n1b");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    drop(runtime);

    let mut runtime = scene("pull-talk");
    kept(&store, &mut runtime);
    let before = asked(&runtime, MORE).len();
    refresh(&mut runtime, long(2));
    let mut answers = 0;
    while answers < 150 && asked(&runtime, MORE).len() > before + answers {
        let next = if answers % 2 == 0 { "c-2" } else { "c-1" };
        answered(
            &mut runtime,
            MORE,
            json!({"comments": [], "nextCursor": next}),
        );
        answers += 1;
    }
    assert_eq!(answers, 100);
}

const COMMENT: &str = "pullRequests.comment";
const REPLY: &str = "pullRequests.replyToThread";
const COMMENT_UNHEARD: &str = "pull-comment-unheard";
const REPLY_UNHEARD: &str = "pull-reply-unheard";
const REVIEW: &str = "pullRequests.submitReview";
const REVIEW_UNHEARD: &str = "pull-review-unheard";

/// A comment and a reply sent, and the app quit before an answer came.
fn cut_off(store: &Store) -> Runtime<App> {
    let mut runtime = scene("pull-talk");
    kept(store, &mut runtime);
    typed(&mut runtime, "pull-draft", "One remark.");
    reach(&mut runtime, "pull-send");
    reach(&mut runtime, "pull-reply:t1");
    typed(&mut runtime, "pull-reply", "One reply.");
    reach(&mut runtime, "pull-reply-send");
    // While they are on their way nothing is in doubt.
    assert!(runtime.find(COMMENT_UNHEARD).is_none());
    assert!(runtime.find(REPLY_UNHEARD).is_none());
    drop(runtime);

    let mut runtime = scene("pull-talk");
    kept(store, &mut runtime);
    refresh(&mut runtime, talk_activity());
    runtime
}

#[test]
fn a_comment_and_a_reply_cut_off_by_a_quit_come_back_as_maybe_posted() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let mut runtime = cut_off(&store);
    assert!(runtime.find(COMMENT_UNHEARD).is_some());
    assert!(runtime.find(REPLY_UNHEARD).is_some());
    assert_eq!(main_of(&runtime).pull_reply().text, "One reply.");

    // Sent again, and heard of: nothing is in doubt, not even after another quit.
    reach(&mut runtime, "pull-send");
    assert!(runtime.find(COMMENT_UNHEARD).is_none());
    answered(&mut runtime, COMMENT, Value::Null);
    read_again(&mut runtime, talk_activity());
    reach(&mut runtime, "pull-reply-send");
    answered(&mut runtime, REPLY, Value::Null);
    read_again(&mut runtime, talk_activity());
    let drafts = store.pull_drafts("env");
    let left = drafts
        .values()
        .any(|one| one.text_unsure || !one.replies_unsure.is_empty());
    assert!(!left);
}

#[test]
fn a_send_that_was_not_answered_stays_in_doubt_and_a_refused_one_does_not() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let mut runtime = scene("pull-talk");
    kept(&store, &mut runtime);
    let answers = [
        ("The host said no.", false),
        ("GitHub returned HTTP 502.", true),
    ];
    for (words, in_doubt) in answers {
        typed(&mut runtime, "pull-draft", " More.");
        reach(&mut runtime, "pull-send");
        let refusal = Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: words.to_owned(),
        };
        let main = runtime.state.main_mut().expect("main");
        issues_scenes::answer(main, COMMENT, Err(refusal));
        settle(&mut runtime);
        assert_eq!(runtime.find(COMMENT_UNHEARD).is_some(), in_doubt, "{words}");
        read_again(&mut runtime, talk_activity());
    }
}

fn answered_no(runtime: &mut Runtime<App>, method: &str, tag: &str, text: &str) {
    let refusal = Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    };
    let main = runtime.state.main_mut().expect("main");
    issues_scenes::answer(main, method, Err(refusal));
    settle(runtime);
}

#[test]
fn a_later_try_that_did_not_go_leaves_the_doubt_of_the_first() {
    const FAILED: &str = "PullRequestOperationError";
    for (field, send, method, note) in [
        ("pull-draft", "pull-send", COMMENT, COMMENT_UNHEARD),
        ("pull-reply", "pull-reply-send", REPLY, REPLY_UNHEARD),
    ] {
        let mut runtime = scene("pull-talk");
        if method == REPLY {
            reach(&mut runtime, "pull-reply:t1");
        }
        typed(&mut runtime, field, "Words.");
        reach(&mut runtime, send);
        answered_no(&mut runtime, method, FAILED, "GitHub returned HTTP 502.");
        read_again(&mut runtime, talk_activity());
        assert!(runtime.find(note).is_some(), "{method}");

        reach(&mut runtime, send);
        answered_no(&mut runtime, method, NOT_REACHED, NOT_CONNECTED);
        assert!(runtime.find(note).is_some(), "{method}: never sent");

        reach(&mut runtime, send);
        answered_no(&mut runtime, method, FAILED, "The host said no.");
        read_again(&mut runtime, talk_activity());
        assert!(runtime.find(note).is_some(), "{method}: refused");

        // Something else done in the thread says nothing of the reply.
        if method == REPLY {
            reach(&mut runtime, "pull-resolve:t1");
            answered(
                &mut runtime,
                "pullRequests.setThreadResolution",
                Value::Null,
            );
            read_again(&mut runtime, talk_activity());
            assert!(runtime.find(note).is_some(), "after a resolve");
        }

        reach(&mut runtime, send);
        answered(&mut runtime, method, Value::Null);
        read_again(&mut runtime, talk_activity());
        assert!(runtime.find(note).is_none(), "{method}: taken");
    }
}

#[test]
fn a_review_cut_off_by_a_quit_comes_back_as_maybe_posted() {
    // With a summary, and an approval without a word.
    for summary in ["Looks right.", ""] {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_owned());
        let start = || {
            let mut runtime = scene("pull-talk");
            kept(&store, &mut runtime);
            runtime
        };
        let mut runtime = start();
        reach(&mut runtime, "pull-mode:approve");
        if !summary.is_empty() {
            typed(&mut runtime, "pull-draft", summary);
        }
        reach(&mut runtime, "pull-send");
        assert_eq!(asked(&runtime, REVIEW).len(), 1, "{summary:?}");
        assert!(runtime.find(REVIEW_UNHEARD).is_none(), "on its way");
        drop(runtime);

        let mut runtime = start();
        assert!(runtime.find(REVIEW_UNHEARD).is_some(), "{summary:?}");

        // Sent again and heard of: nothing is in doubt, not even after another quit.
        refresh(&mut runtime, talk_activity());
        reach(&mut runtime, "pull-send");
        assert!(runtime.find(REVIEW_UNHEARD).is_none());
        answered(&mut runtime, REVIEW, Value::Null);
        drop(runtime);
        assert!(start().find(REVIEW_UNHEARD).is_none(), "{summary:?}");
    }
}
