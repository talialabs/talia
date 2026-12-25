//! What is done with a pull request: from the list, and written on its page.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::notices::Kind;
use talia_native::app::pull_edit::Part;
use talia_native::issues_scenes;
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native_client::workflows::Pull;
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal, Store};

use crate::pulls::{asked, press, row, says};
use crate::window::main_of;
use crate::{scene, scene_timed, settle};

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// The page with a clock the test moves.
fn timed() -> Runtime<App> {
    timed_scene("pull-talk")
}

fn timed_scene(name: &str) -> Runtime<App> {
    scene_timed(name, || talia_native::scenes::NOW + LATER.get())
}

fn pass(runtime: &mut Runtime<App>, time: i64) {
    LATER.set(LATER.get() + time);
    // For the pointer too: what comes sooner than a double click at one place is not heard.
    crate::double_press::wait(runtime, time.min(2_000) as f64 / 1_000.0);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// "Close with comment", pressed and pressed again.
fn close_twice(runtime: &mut Runtime<App>) {
    reach(runtime, "pull-comment-close");
    pass(runtime, 800);
    reach(runtime, "pull-comment-close");
}

fn answered(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

fn speed(runtime: &mut Runtime<App>, held: bool) {
    runtime.state.main_mut().expect("main").set_pull_speed(held);
    settle(runtime);
}

fn button(action: &str, number: u64) -> String {
    format!("pull-quick:{action}:github.com:Harbour/Lighthouse#{number}")
}

fn told(runtime: &Runtime<App>) -> Vec<(Kind, String, Option<String>)> {
    main_of(runtime).notices_said()
}

fn newest(runtime: &Runtime<App>) -> (Kind, String, Option<String>) {
    told(runtime).into_iter().next().expect("a notice")
}

/// A detail that may be merged.
fn detail(stack_actions: bool) -> Value {
    json!({
        "state": "open", "isDraft": false, "mergeability": "mergeable", "headSha": "4f1c2ab",
        "capabilities": {"actions": ["merge"], "mergeMethods": ["merge", "squash"],
            "stackActions": stack_actions},
        "viewerPermissions": {"actions": ["merge"]},
        "mergeCapabilities": {"merge": true, "squash": true},
    })
}

#[test]
fn shift_shows_what_a_row_can_do_and_one_press_does_it_once() {
    let mut runtime = scene("pulls-quick");
    assert!(runtime.find(&button("close", 44)).is_some());
    assert!(runtime.find(&button("merge", 44)).is_some());
    // A draft is offered to be made ready, not merged.
    assert!(runtime.find(&button("ready", 40)).is_some());
    assert!(runtime.find(&button("merge", 40)).is_none());
    speed(&mut runtime, false);
    assert!(runtime.find(&button("close", 44)).is_none());

    speed(&mut runtime, true);
    press(&mut runtime, &button("close", 44));
    // The row's own press did not open it.
    assert!(main_of(&runtime).pulls.chosen().is_none());
    press(&mut runtime, &button("close", 44));
    let sent = asked(&runtime, "pullRequests.runAction");
    assert_eq!(
        sent,
        [
            json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
            "number": 44, "action": "close"})
        ]
    );
    // What runs stays shown when Shift is let go.
    speed(&mut runtime, false);
    assert!(runtime.find(&button("close", 44)).is_some());
    let lists = asked(&runtime, "pullRequests.invalidate").len();
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    assert!(runtime.find(&button("close", 44)).is_none());
    assert_eq!(
        told(&runtime)
            .last()
            .map(|(kind, title, _)| (*kind, title.as_str())),
        Some((Kind::Success, "Pull request closed"))
    );
    assert_eq!(asked(&runtime, "pullRequests.invalidate").len(), lists + 1);
}

#[test]
fn a_quick_merge_reads_it_first_and_names_the_head_it_read() {
    let mut runtime = scene("pulls-quick");
    press(&mut runtime, &button("merge", 44));
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    answered(&mut runtime, "pullRequests.detail", Ok(detail(true)));
    answered(&mut runtime, "pullRequests.stack", Ok(Value::Null));
    let sent = asked(&runtime, "pullRequests.runAction");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["action"], "merge");
    assert_eq!(sent[0]["mergeMethod"], "merge");
    assert_eq!(sent[0]["expectedHeadSha"], "4f1c2ab");
    answered(
        &mut runtime,
        "pullRequests.runAction",
        Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke.".to_owned(),
        }),
    );
    let last = newest(&runtime);
    assert_eq!(last.1, "No answer came; it may have been done");
}

#[test]
fn a_row_that_is_ready_merges_on_a_second_press_and_the_others_open() {
    let mut runtime = timed_scene("pulls-ready");
    let need = |number: u64| format!("pull-need:github.com:Harbour/Lighthouse#{number}");
    let sent = |runtime: &Runtime<App>| asked(runtime, "pullRequests.detail").len();
    press(&mut runtime, &need(42));
    assert_eq!(sent(&runtime), 0);
    assert!(says(&runtime, "Confirm merge #42?"));
    // The question ends by itself, and the next press asks again.
    pass(&mut runtime, 3_001);
    assert!(says(&runtime, "Merge #42") && !says(&runtime, "Confirm merge"));
    press(&mut runtime, &need(42));
    pass(&mut runtime, 1_000);
    // A press elsewhere takes the question back.
    press(&mut runtime, "pulls-refresh");
    assert!(!says(&runtime, "Confirm merge #42?"));
    pass(&mut runtime, 1_000);
    press(&mut runtime, &need(42));
    pass(&mut runtime, 1_000);
    press(&mut runtime, &need(42));
    assert_eq!(sent(&runtime), 1);
    assert!(main_of(&runtime).pulls.chosen().is_none());
    // The host says that new checks fail: nothing is merged.
    let mut now = detail(false);
    now["baseBranch"] = "main".into();
    now["updatedAt"] = "2026-12-21T09:30:00.000Z".into();
    now["checks"] = json!([{"name": "build", "status": "failure"}]);
    answered(&mut runtime, "pullRequests.detail", Ok(now.clone()));
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    assert_eq!(newest(&runtime).1, "Could not merge this pull request");
    now["checks"] = json!([{"name": "build", "status": "success"}]);
    pass(&mut runtime, 1_000);
    press(&mut runtime, &need(42));
    pass(&mut runtime, 1_000);
    press(&mut runtime, &need(42));
    answered(&mut runtime, "pullRequests.detail", Ok(now));
    let merged = asked(&runtime, "pullRequests.runAction");
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0]["number"], 42);
    assert_eq!(merged[0]["action"], "merge");
    assert_eq!(merged[0]["expectedHeadSha"], "4f1c2ab");
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));

    // With Shift held the row's quick actions are there instead.
    speed(&mut runtime, true);
    assert!(runtime.find(&need(44)).is_none());
    speed(&mut runtime, false);
    press(&mut runtime, &need(44));
    let chosen = main_of(&runtime).pulls.chosen().map(|one| one.number);
    assert_eq!(chosen, Some(44));
}

#[test]
fn a_drag_from_close_does_not_reach_the_layers_a_stack_folds_away() {
    let mut runtime = scene("pulls-stack");
    let key = |number: u64| format!("github.com:Harbour/Lighthouse#{number}");
    let main = runtime.state.main_mut().expect("the main screen");
    main.sweep_pulls(&key(35), Some(-1));
    assert!(main.pull_swept(&key(35)) && !main.pull_swept(&key(37)));
}

#[test]
fn a_stack_is_not_merged_from_its_row() {
    let mut runtime = scene("pulls-quick");
    press(&mut runtime, &button("merge", 44));
    answered(&mut runtime, "pullRequests.detail", Ok(detail(true)));
    answered(
        &mut runtime,
        "pullRequests.stack",
        Ok(json!({"layers": []})),
    );
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    let last = newest(&runtime);
    assert_eq!(last.1, "Could not merge this pull request");
    assert_eq!(
        last.2.as_deref(),
        Some("#44: Open this pull request to merge its stack.")
    );
    // The row offers it again.
    assert!(runtime.find(&button("merge", 44)).is_some());
}

#[test]
fn the_list_is_narrowed_to_one_forge_and_the_others_stay_offered() {
    let mut runtime = scene("pulls-forges");
    assert!(runtime.find("pull-host-off:git.example.invalid").is_some());
    press(&mut runtime, "pull-host:github.com");
    let list = asked(&runtime, "pullRequests.list");
    assert_eq!(list.last().expect("a list")["host"], "github.com");
    assert!(runtime.find(&row(44)).is_some());
    press(&mut runtime, "pull-host");
    assert!(runtime.find("pull-host-off:git.example.invalid").is_some());
    press(&mut runtime, "pull-host:all");
    let list = asked(&runtime, "pullRequests.list");
    assert_eq!(list.last().expect("a list").get("host"), None);
}

/// Turns the panel until this control is in the window, and presses it.
pub(crate) fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

/// Types into the field, without Return.
pub(crate) fn typed(runtime: &mut Runtime<App>, key: &str, words: &str) {
    reach(runtime, key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn returns(runtime: &mut Runtime<App>, mods: Mods) {
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods,
    });
    settle(runtime);
}

/// ⌘ on macOS, Control elsewhere.
fn command() -> Mods {
    Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

/// Answers the reads that follow a write.
fn read_again(runtime: &mut Runtime<App>) {
    answered(runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(runtime, "pullRequests.detail", Ok(talk_detail()));
    answered(runtime, "pullRequests.activity", Ok(talk_activity()));
}

fn lost() -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    }
}

#[test]
fn an_approval_names_the_head_on_screen_and_goes_once() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "pull-mode:approve");
    reach(&mut runtime, "pull-send");
    reach(&mut runtime, "pull-send");
    assert_eq!(
        asked(&runtime, "pullRequests.submitReview"),
        [
            json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
            "number": 44, "verdict": "approve", "body": "", "comments": [],
            "expectedHeadSha": "4f1c2ab"})
        ]
    );
    answered(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    assert_eq!(newest(&runtime).1, "Review submitted");
}

#[test]
fn words_stay_after_a_lost_answer_and_leave_once_the_host_has_them() {
    let mut runtime = scene("pull-talk");
    typed(&mut runtime, "pull-draft", "Looks right");
    reach(&mut runtime, "pull-send");
    let sent = asked(&runtime, "pullRequests.comment");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], "Looks right");
    answered(&mut runtime, "pullRequests.comment", Err(lost()));
    assert_eq!(newest(&runtime).1, "No answer came; it may have been done");
    assert_eq!(main_of(&runtime).pull_draft().text, "Looks right");
    read_again(&mut runtime);
    reach(&mut runtime, "pull-send");
    answered(&mut runtime, "pullRequests.comment", Ok(Value::Null));
    assert_eq!(main_of(&runtime).pull_draft().text, "");
}

#[test]
fn a_thread_is_answered_and_resolved() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "pull-reply:t1");
    typed(&mut runtime, "pull-reply", "It is checked first.");
    reach(&mut runtime, "pull-reply-send");
    let sent = asked(&runtime, "pullRequests.replyToThread");
    assert_eq!(sent[0]["threadId"], "t1");
    assert_eq!(sent[0]["body"], "It is checked first.");
    answered(&mut runtime, "pullRequests.replyToThread", Ok(Value::Null));
    assert!(runtime.find("pull-reply").is_none());
    read_again(&mut runtime);
    reach(&mut runtime, "pull-resolve:t1");
    let sent = asked(&runtime, "pullRequests.setThreadResolution");
    assert_eq!(sent[0]["resolved"], true);
    // The resolved one is left out until asked for, then in the folded end, where it can be
    // opened and unresolved.
    assert!(runtime.find("pull-resolve:t2").is_none());
    reach(&mut runtime, "pull-talk-filter");
    press(&mut runtime, "pull-talk-resolved");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    reach(&mut runtime, "pull-talk-fold");
    reach(&mut runtime, "pull-unfold:t2");
    reach(&mut runtime, "pull-resolve:t2");
    let sent = asked(&runtime, "pullRequests.setThreadResolution");
    assert_eq!(sent.last().expect("sent")["resolved"], false);
}

#[test]
fn a_reaction_shows_at_once_and_is_taken_back_when_refused() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "reaction::rocket");
    let sent = asked(&runtime, "pullRequests.setReaction");
    assert_eq!(sent[0]["content"], "rocket");
    assert_eq!(sent[0]["reacted"], false);
    assert_eq!(sent[0].get("subjectId"), None);
    let rocket = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let read = talia_native_client::pull_talk::read(&talk_activity());
        main.pull_reactions("", &read.reactions)[0].count
    };
    assert_eq!(rocket(&runtime), 1);
    answered(
        &mut runtime,
        "pullRequests.setReaction",
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: r#"{"detail":"Not allowed."}"#.to_owned(),
        }),
    );
    assert_eq!(rocket(&runtime), 2);
    let last = newest(&runtime);
    assert_eq!(last.1, "The reaction could not be saved");
}

#[test]
fn return_is_a_new_line_and_only_with_the_command_key_sends() {
    let mut runtime = scene("pull-talk");
    typed(&mut runtime, "pull-draft", "One");
    returns(&mut runtime, Mods::default());
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    returns(&mut runtime, command());
    let sent = asked(&runtime, "pullRequests.comment");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"], "One");
    reach(&mut runtime, "pull-reply:t1");
    typed(&mut runtime, "pull-reply", "Two");
    returns(&mut runtime, Mods::default());
    assert!(asked(&runtime, "pullRequests.replyToThread").is_empty());
    returns(&mut runtime, command());
    assert_eq!(asked(&runtime, "pullRequests.replyToThread").len(), 1);
}

/// The host is read again and has this head.
fn pushed(runtime: &mut Runtime<App>, head: &str) {
    let mut detail = talk_detail();
    detail["headSha"] = head.into();
    answered(runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(runtime, "pullRequests.detail", Ok(detail));
    answered(runtime, "pullRequests.activity", Ok(talk_activity()));
}

fn approved_head(runtime: &mut Runtime<App>) -> Value {
    reach(runtime, "pull-mode:approve");
    reach(runtime, "pull-send");
    let sent = asked(runtime, "pullRequests.submitReview");
    sent.last().expect("a review")["expectedHeadSha"].clone()
}

#[test]
fn a_head_that_was_not_shown_is_not_approved() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "pull-refresh");
    pushed(&mut runtime, "9999999aaaa");
    assert!(runtime.find("pull-load").is_some());
    assert_eq!(approved_head(&mut runtime), "4f1c2ab");
    // Refused: the page reads again, and a second press still names what was shown.
    let refused = Refusal {
        tag: "PullRequestOperationError".to_owned(),
        text: "The head branch was modified.".to_owned(),
    };
    answered(&mut runtime, "pullRequests.submitReview", Err(refused));
    pushed(&mut runtime, "9999999aaaa");
    assert_eq!(approved_head(&mut runtime), "4f1c2ab");
    answered(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    pushed(&mut runtime, "9999999aaaa");
    reach(&mut runtime, "pull-load");
    pushed(&mut runtime, "9999999aaaa");
    assert!(runtime.find("pull-load").is_none());
    assert_eq!(approved_head(&mut runtime), "9999999aaaa");
}

fn refused(text: &str) -> Refusal {
    Refusal {
        tag: "PullRequestOperationError".to_owned(),
        text: text.to_owned(),
    }
}

fn never_sent() -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: NOT_CONNECTED.to_owned(),
    }
}

/// Goes to another pull request of the list.
fn turn_to(runtime: &mut Runtime<App>, number: u64) {
    press(runtime, &row(number));
}

#[test]
fn a_refused_review_keeps_its_words_and_one_never_sent_says_so() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "pull-mode:request-changes");
    typed(&mut runtime, "pull-draft", "Not yet");
    reach(&mut runtime, "pull-send");
    let why = refused("Can not request changes on your own pull request.");
    answered(&mut runtime, "pullRequests.submitReview", Err(why));
    let notice = newest(&runtime);
    assert_eq!(notice.1, "The review could not be submitted");
    assert!(notice.2.expect("why").contains("your own pull request"));
    assert_eq!(main_of(&runtime).pull_draft().text, "Not yet");
    read_again(&mut runtime);
    reach(&mut runtime, "pull-send");
    answered(&mut runtime, "pullRequests.submitReview", Err(never_sent()));
    let notice = newest(&runtime);
    let why = notice.2.expect("why");
    assert!(why.ends_with("Nothing was sent."), "{why}");
    // After one that was taken the composer is back at a comment.
    reach(&mut runtime, "pull-send");
    answered(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    assert_eq!(main_of(&runtime).pull_mode(), Some("comment"));
}

/// A link can write the repository in other letters than the list does: the unsent words are the
/// same pull request's.
#[test]
fn a_pull_request_has_one_draft_however_its_address_is_written() {
    let mut runtime = scene("pull-talk");
    typed(&mut runtime, "pull-draft", "Not sent yet");
    let of = |repository: &str| Pull {
        project: "p1".to_owned(),
        host: Some("GitHub.com".to_owned()),
        repository: repository.to_owned(),
        number: 44,
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_pull_page(of("harbour/lighthouse"));
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pull_draft().text, "Not sent yet");
    typed(&mut runtime, "pull-draft", ", and more");
    turn_to(&mut runtime, 42);
    assert_eq!(main_of(&runtime).pull_draft().text, "");
    turn_to(&mut runtime, 44);
    assert_eq!(
        main_of(&runtime).pull_draft().text,
        "Not sent yet, and more"
    );
}

#[test]
fn an_answer_after_the_page_changed_leaves_the_other_page_alone() {
    let mut runtime = scene("pull-talk");
    typed(&mut runtime, "pull-draft", "For this one");
    reach(&mut runtime, "pull-send");
    turn_to(&mut runtime, 42);
    answered(&mut runtime, "pullRequests.comment", Err(lost()));
    let notice = newest(&runtime);
    assert!(notice.2.expect("which").starts_with("#44:"));
    assert_eq!(main_of(&runtime).pull_draft().text, "");
    // A press drawn for the page that was left does nothing.
    let main = runtime.state.main_mut().expect("the main screen");
    main.send_pull_review("p1:github.com/harbour/lighthouse#44", "comment", None);
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "pullRequests.comment").len(), 1);
    turn_to(&mut runtime, 44);
    assert_eq!(main_of(&runtime).pull_draft().text, "For this one");
}

#[test]
fn a_lost_reply_resolving_or_reaction_is_not_said_to_have_failed() {
    let mut runtime = scene("pull-talk");
    let unsure = "No answer came; it may have been done";
    reach(&mut runtime, "pull-reply:t1");
    typed(&mut runtime, "pull-reply", "  Soon.  ");
    reach(&mut runtime, "pull-reply-send");
    assert_eq!(
        asked(&runtime, "pullRequests.replyToThread")[0]["body"],
        "Soon."
    );
    answered(&mut runtime, "pullRequests.replyToThread", Err(lost()));
    assert_eq!(newest(&runtime).1, unsure);
    assert!(runtime.find("pull-reply").is_some());
    // A read of the conversation that fails leaves it and the reply where they are.
    answered(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(&mut runtime, "pullRequests.detail", Ok(talk_detail()));
    answered(
        &mut runtime,
        "pullRequests.activity",
        Err(refused("Try later.")),
    );
    assert!(runtime.find("pull-reply").is_some());
    assert!(says(&runtime, "Try later."));
    reach(&mut runtime, "pull-resolve:t1");
    let gateway = refused("GitHub returned HTTP 502.");
    answered(
        &mut runtime,
        "pullRequests.setThreadResolution",
        Err(gateway),
    );
    assert_eq!(newest(&runtime).1, unsure);
    let main = runtime.state.main_mut().expect("the main screen");
    let page = "p1:github.com/harbour/lighthouse#44";
    main.react_to_pull(page, "", "heart", true);
    settle(&mut runtime);
    answered(&mut runtime, "pullRequests.setReaction", Err(lost()));
    assert_eq!(newest(&runtime).1, unsure);
}

#[test]
fn a_comment_sent_while_the_server_was_put_aside_does_not_come_back_after_a_quit() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let mut runtime = scene("pull-talk");
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_pull_drafts(store.clone(), "env".to_owned());
    settle(&mut runtime);
    typed(&mut runtime, "pull-draft", "Sent once");
    reach(&mut runtime, "pull-send");
    runtime.state.put_aside_scripted("env");
    settle(&mut runtime);
    // Written when the server is left.
    let kept = store.pull_drafts("env");
    assert_eq!(kept.values().next().expect("a draft").text, "Sent once");
    let aside = runtime.state.scripted_aside("env").expect("put aside");
    issues_scenes::answer(aside, "pullRequests.comment", Ok(Value::Null));
    runtime.update(talia_native::app::quit);
    assert!(store.pull_drafts("env").is_empty());
}

#[test]
fn a_draft_comes_back_with_its_verdict_and_a_failed_write_is_tried_again() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("store"));
    // Where the folder should be there is a file, so nothing can be written.
    std::fs::write(folder.path().join("store"), "").expect("a file in the way");
    let mut runtime = scene("pull-talk");
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_pull_drafts(store.clone(), "env".to_owned());
    main.set_pull_mode("request-changes");
    typed(&mut runtime, "pull-draft", "Not yet");
    assert_eq!(newest(&runtime).1, "The unsent comment could not be saved");
    std::fs::remove_file(folder.path().join("store")).expect("out of the way");
    typed(&mut runtime, "pull-draft", ".");
    let kept = store.pull_drafts("env");
    let kept = kept.values().next().expect("a draft");
    assert_eq!(kept.summary.as_deref(), Some("Not yet."));
    assert_eq!(kept.mode.as_deref(), Some("request-changes"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = folder.path().join("store/pull-drafts.json");
        let mode = std::fs::metadata(file)
            .expect("the file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    store.forget_pull_drafts("env").expect("removed");
    assert!(store.pull_drafts("env").is_empty());
}

#[test]
fn a_comment_and_a_review_summary_are_two_drafts() {
    let mut runtime = scene("pull-talk");
    typed(&mut runtime, "pull-draft", "A remark");
    reach(&mut runtime, "pull-mode:approve");
    typed(&mut runtime, "pull-draft", "A verdict");
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.pull_draft().text, "A verdict");
    // Back at "Comment" a started summary is what is shown, and goes as a review.
    reach(&mut runtime, "pull-mode:comment");
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.pull_draft().text, "A verdict");
    assert!(runtime.find("pull-comment-close").is_none());
    reach(&mut runtime, "pull-send");
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    let sent = asked(&runtime, "pullRequests.submitReview");
    assert_eq!(sent[0]["verdict"], "comment");
    assert_eq!(sent[0]["body"], "A verdict");
    answered(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.pull_draft().text, "A remark");
}

#[test]
fn close_with_comment_takes_two_presses_and_comments_first() {
    let mut runtime = timed();
    typed(&mut runtime, "pull-draft", "Superseded");
    reach(&mut runtime, "pull-comment-close");
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    // Other words are another question.
    typed(&mut runtime, "pull-draft", ".");
    reach(&mut runtime, "pull-comment-close");
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    // A quick second press sends neither, and the question ends by itself.
    pass(&mut runtime, 450);
    reach(&mut runtime, "pull-comment-close");
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    pass(&mut runtime, 3_000);
    assert!(!main_of(&runtime).pull_close_armed());
    reach(&mut runtime, "pull-comment-close");
    assert!(asked(&runtime, "pullRequests.comment").is_empty());
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-comment-close");
    let sent = asked(&runtime, "pullRequests.comment");
    assert_eq!(sent[0]["body"], "Superseded.");
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    answered(&mut runtime, "pullRequests.comment", Ok(Value::Null));
    assert_eq!(
        asked(&runtime, "pullRequests.runAction")[0]["action"],
        "close"
    );
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.pull_sending(), "busy until the second answer");
    answered(&mut runtime, "pullRequests.runAction", Err(lost()));
    assert_eq!(newest(&runtime).1, "No answer came; it may have been done");
}

#[test]
fn a_comment_the_host_refuses_closes_nothing() {
    let mut runtime = timed();
    typed(&mut runtime, "pull-draft", "No");
    close_twice(&mut runtime);
    answered(&mut runtime, "pullRequests.comment", Err(lost()));
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.pull_draft().text, "No");
}

#[test]
fn a_close_that_is_not_sent_says_that_the_comment_is_in() {
    let mut runtime = timed();
    typed(&mut runtime, "pull-draft", "Done with");
    close_twice(&mut runtime);
    answered(&mut runtime, "pullRequests.comment", Ok(Value::Null));
    answered(&mut runtime, "pullRequests.runAction", Err(never_sent()));
    let said = newest(&runtime).2.expect("words");
    assert!(said.contains("The comment was posted."), "{said}");
    assert!(!said.contains("Nothing was sent"), "{said}");
}

#[test]
fn a_draft_of_an_old_file_keeps_a_verdicts_words_with_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let load = |runtime: &mut Runtime<App>| {
        let store = Store::new(folder.path().to_owned());
        let main = runtime.state.main_mut().expect("the main screen");
        main.load_pull_drafts(store, "env".to_owned());
        settle(runtime);
    };
    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    typed(&mut runtime, "pull-draft", "Ship it");
    drop(runtime);
    // As the one field and its verdict were written before.
    let file = folder.path().join("pull-drafts.json");
    let text = std::fs::read_to_string(&file).expect("the drafts");
    let mut all: Value = serde_json::from_str(&text).expect("JSON");
    for draft in all["env"].as_object_mut().expect("pages").values_mut() {
        *draft = json!({"text": "Ship it", "mode": "approve"});
    }
    std::fs::write(&file, all.to_string()).expect("written");
    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    assert_eq!(main_of(&runtime).pull_draft().text, "Ship it");
    reach(&mut runtime, "pull-send");
    let sent = asked(&runtime, "pullRequests.submitReview");
    assert_eq!(sent[0]["verdict"], "approve");
    assert_eq!(sent[0]["body"], "Ship it");
}

#[test]
fn a_comment_is_rewritten_in_place_and_stays_open_until_the_host_has_it() {
    let mut runtime = timed();
    // Only where the host says it may be.
    assert!(runtime.find("pull-edit:n1").is_none());
    reach(&mut runtime, "pull-edit:c1");
    typed(&mut runtime, "pull-comment-edit", " Twice.");
    returns(&mut runtime, Mods::default());
    assert!(asked(&runtime, "pullRequests.updateComment").is_empty());
    reach(&mut runtime, "pull-comment-save");
    assert!(asked(&runtime, "pullRequests.updateComment").is_empty());
    read_talk(&mut runtime, talk_activity());
    let sent = asked(&runtime, "pullRequests.updateComment");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["commentId"], "c1");
    assert_eq!(sent[0]["kind"], "issue-comment");
    let body = sent[0]["body"].as_str().expect("words");
    assert!(body.contains("Twice."), "{body}");
    answered(&mut runtime, "pullRequests.updateComment", Err(lost()));
    assert_eq!(newest(&runtime).1, "No answer came; it may have been done");
    assert!(runtime.find("pull-comment-edit").is_some());
    read_again(&mut runtime);
    // Changed on the host meanwhile: shown, and sent only under a second press.
    let mut theirs = talk_activity();
    theirs["comments"][0]["body"] = json!("Somebody else wrote this.");
    reach(&mut runtime, "pull-comment-save");
    read_talk(&mut runtime, theirs.clone());
    assert_eq!(asked(&runtime, "pullRequests.updateComment").len(), 1);
    assert!(says(&runtime, "Somebody else wrote this."));
    read_again(&mut runtime);
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-comment-save");
    read_talk(&mut runtime, theirs);
    assert_eq!(asked(&runtime, "pullRequests.updateComment").len(), 2);
    answered(&mut runtime, "pullRequests.updateComment", Ok(Value::Null));
    assert!(runtime.find("pull-comment-edit").is_none());
}

#[test]
fn without_the_right_to_write_nothing_that_writes_is_offered() {
    let mut runtime = scene("pull-talk");
    assert!(runtime.find("pull-send").is_some());
    let main = runtime.state.main_mut().expect("the main screen");
    main.note_pull_session(&json!({"authenticated": true,
        "permissions": ["orchestration:read"]}));
    settle(&mut runtime);
    for key in [
        "pull-send",
        "pull-draft",
        "pull-reply:t1",
        "pull-resolve:t1",
    ] {
        assert!(runtime.find(key).is_none(), "{key}");
    }
    speed(&mut runtime, true);
    assert!(runtime.find(&button("merge", 44)).is_none());
}

#[test]
fn what_was_written_is_there_after_a_quit() {
    let folder = tempfile::tempdir().expect("a folder");
    let load = |runtime: &mut Runtime<App>| {
        let store = Store::new(folder.path().to_owned());
        let main = runtime.state.main_mut().expect("the main screen");
        main.load_pull_drafts(store, "env".to_owned());
        settle(runtime);
    };
    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    typed(&mut runtime, "pull-draft", "Half a thought");
    drop(runtime);
    let mut runtime = scene("pull-talk");
    load(&mut runtime);
    assert_eq!(main_of(&runtime).pull_draft().text, "Half a thought");
}

#[test]
fn labels_go_when_the_list_closes_and_only_what_differs() {
    let mut runtime = scene("pull-labels");
    reach(&mut runtime, "pick-label:lamp");
    reach(&mut runtime, "pick-label:bug");
    assert!(asked(&runtime, "pullRequests.setLabels").is_empty());
    reach(&mut runtime, "pull-labels");
    assert!(runtime.find("pick-menu").is_none());
    // Adding goes first, and taking off once it is done.
    let sent = asked(&runtime, "pullRequests.setLabels");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0]["labels"], &sent[0]["applied"]),
        (&json!(["lamp"]), &json!(true))
    );
    answered(&mut runtime, "pullRequests.setLabels", Ok(Value::Null));
    let sent = asked(&runtime, "pullRequests.setLabels");
    assert_eq!(sent.len(), 2);
    assert_eq!(
        (&sent[1]["labels"], &sent[1]["applied"]),
        (&json!(["bug"]), &json!(false))
    );
    answered(&mut runtime, "pullRequests.setLabels", Err(never_sent()));
    let said = newest(&runtime).2.expect("words");
    assert!(said.contains("The rest was not sent."), "{said}");
}

#[test]
fn reviewers_are_asked_only_by_the_button_that_names_them() {
    // Closing the list, and Return in the search, ask nobody.
    let mut runtime = scene("pull-reviewers");
    reach(&mut runtime, "pick-person:user:U1");
    typed(&mut runtime, "pick-search", "ju");
    returns(&mut runtime, command());
    reach(&mut runtime, "pull-reviewers");
    assert!(runtime.find("pick-menu").is_none());
    assert!(asked(&runtime, "pullRequests.requestReviewers").is_empty());

    let mut runtime = scene("pull-reviewers");
    reach(&mut runtime, "pick-person:user:U1");
    reach(&mut runtime, "pick-person:user:U2");
    typed(&mut runtime, "pick-search", "ju");
    let main = runtime.state.main_mut().expect("the main screen");
    let words = main.pull_reviewer_words().expect("somebody is picked");
    assert!(words.starts_with("Ask "), "{words}");
    assert!(words.contains("take back the request to "), "{words}");
    assert!(asked(&runtime, "pullRequests.requestReviewers").is_empty());
    reach(&mut runtime, "pick-send");
    let sent = asked(&runtime, "pullRequests.requestReviewers");
    assert_eq!(sent[0]["reviewers"], json!([{"id": "U2", "kind": "user"}]));
    assert_eq!(sent[0]["requested"], false);
    answered(
        &mut runtime,
        "pullRequests.requestReviewers",
        Ok(Value::Null),
    );
    let sent = asked(&runtime, "pullRequests.requestReviewers");
    assert_eq!(sent[1]["reviewers"], json!([{"id": "U1", "kind": "user"}]));
    assert_eq!(sent[1]["requested"], true);
}

#[test]
fn escape_closes_a_list_of_the_pull_request_from_its_search_field() {
    for scene_name in ["pull-reviewers", "pull-labels"] {
        let mut runtime = scene(scene_name);
        typed(&mut runtime, "pick-search", "l");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(runtime.find("pick-menu").is_none(), "{scene_name}");
        assert!(runtime.find("pick-scrim").is_none(), "{scene_name}");
        // Nobody is asked by leaving.
        assert!(asked(&runtime, "pullRequests.requestReviewers").is_empty());
    }
}

#[test]
fn a_title_and_a_description_stay_open_until_the_host_has_them() {
    let runtime = scene("pull-talk");
    assert!(runtime.find("pull-title-edit").is_none());
    let mut runtime = scene("pull-rewrite");
    typed(&mut runtime, "pull-title-field", " again");
    reach(&mut runtime, "pull-title-save");
    // The host is read first.
    assert!(asked(&runtime, "pullRequests.update").is_empty());
    read_first(&mut runtime, talk_detail());
    let sent = asked(&runtime, "pullRequests.update");
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]["title"]
            .as_str()
            .expect("a title")
            .contains(" again")
    );
    assert!(sent[0].get("body").is_none());
    answered(&mut runtime, "pullRequests.update", Err(lost()));
    assert!(runtime.find("pull-title-field").is_some());
    // A press of another page's Cancel drops nothing here.
    let main = runtime.state.main_mut().expect("the main screen");
    main.cancel_pull_edit("another page", Part::Body);
    assert!(main.pull_field(Part::Body).is_some());
    reach(&mut runtime, "pull-body-cancel");
    assert!(runtime.find("pull-body-field").is_none());
}

#[test]
fn a_description_being_rewritten_folds_away_and_keeps_its_words() {
    let mut runtime = scene("pull-rewrite");
    typed(&mut runtime, "pull-body-field", " Mine.");
    reach(&mut runtime, "pull-body-fold");
    for gone in ["pull-body-field", "pull-body-save", "pull-body-edit"] {
        assert!(runtime.find(gone).is_none(), "{gone}");
    }
    assert!(runtime.find("pull-title-field").is_some(), "its own part");
    reach(&mut runtime, "pull-body-fold");
    assert!(runtime.find("pull-body-save").is_some());
    let main = runtime.state.main().expect("the main screen");
    let field = main.pull_field(Part::Body).expect("the field");
    assert!(field.text.contains(" Mine."), "{}", field.text);
}

/// "Edit" is in the part that folds: while that is shut there is nothing it could open.
#[test]
fn a_folded_description_offers_no_edit() {
    let mut runtime = scene("pull-rewrite");
    reach(&mut runtime, "pull-body-cancel");
    assert!(runtime.find("pull-body-edit").is_some());
    reach(&mut runtime, "pull-body-fold");
    assert!(runtime.find("pull-body-edit").is_none());
    reach(&mut runtime, "pull-body-fold");
    assert!(runtime.find("pull-body-edit").is_some());
}

fn read_first(runtime: &mut Runtime<App>, detail: Value) {
    answered(runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(runtime, "pullRequests.detail", Ok(detail));
}

#[test]
fn a_description_changed_on_the_host_is_shown_before_anything_goes_over_it() {
    let mut runtime = timed_scene("pull-rewrite");
    typed(&mut runtime, "pull-body-field", " Mine.");
    reach(&mut runtime, "pull-body-save");
    let mut theirs = talk_detail();
    theirs["body"] = json!("Somebody else wrote this.");
    read_first(&mut runtime, theirs.clone());
    assert!(asked(&runtime, "pullRequests.update").is_empty());
    assert!(runtime.find("pull-body-changed").is_some());
    assert!(says(&runtime, "Somebody else wrote this."));
    read_again(&mut runtime);
    // Too soon after the newer text appeared to have read it.
    let reads = asked(&runtime, "pullRequests.invalidate").len();
    pass(&mut runtime, 100);
    reach(&mut runtime, "pull-body-save");
    assert_eq!(asked(&runtime, "pullRequests.invalidate").len(), reads);
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-body-save");
    read_first(&mut runtime, theirs);
    let sent = asked(&runtime, "pullRequests.update");
    assert_eq!(sent.len(), 1);
    let body = sent[0]["body"].as_str().expect("a body");
    assert!(body.contains(" Mine."), "{body}");
}

fn read_talk(runtime: &mut Runtime<App>, activity: Value) {
    answered(runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(runtime, "pullRequests.activity", Ok(activity));
}

/// The rewriting of a comment that somebody else has changed, after the newer text was shown.
fn rewrite_over_theirs() -> Runtime<App> {
    let mut runtime = timed();
    reach(&mut runtime, "pull-edit:c1");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    reach(&mut runtime, "pull-comment-save");
    read_talk(&mut runtime, theirs());
    read_again(&mut runtime);
    runtime
}

fn theirs() -> Value {
    let mut activity = talk_activity();
    activity["comments"][0]["body"] = json!("Somebody else wrote this.");
    activity
}

fn reads(runtime: &Runtime<App>) -> usize {
    asked(runtime, "pullRequests.invalidate").len()
}

#[test]
fn save_over_it_takes_no_early_press_and_no_return_on_a_comment() {
    let mut runtime = rewrite_over_theirs();
    let before = reads(&runtime);
    pass(&mut runtime, 100);
    reach(&mut runtime, "pull-comment-save");
    assert_eq!(reads(&runtime), before);
    pass(&mut runtime, 800);
    reach(&mut runtime, "pull-comment-edit");
    returns(&mut runtime, command());
    assert_eq!(reads(&runtime), before);
    reach(&mut runtime, "pull-comment-save");
    assert_eq!(reads(&runtime), before + 1);
}

#[test]
fn return_does_not_save_over_a_changed_title_or_description() {
    for (name, field, save, mods) in [
        (
            "title",
            "pull-title-field",
            "pull-title-save",
            Mods::default(),
        ),
        ("body", "pull-body-field", "pull-body-save", command()),
    ] {
        let mut runtime = timed_scene("pull-rewrite");
        typed(&mut runtime, field, " Mine.");
        reach(&mut runtime, save);
        let mut theirs = talk_detail();
        theirs[name] = json!("Somebody else wrote this.");
        read_first(&mut runtime, theirs);
        read_again(&mut runtime);
        pass(&mut runtime, 800);
        let before = reads(&runtime);
        reach(&mut runtime, field);
        returns(&mut runtime, mods);
        assert_eq!(reads(&runtime), before, "{name}");
        reach(&mut runtime, save);
        assert_eq!(reads(&runtime), before + 1, "{name}");
    }
}

#[test]
fn a_comment_being_saved_is_written_once() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "pull-edit:c1");
    typed(&mut runtime, "pull-comment-edit", " Once.");
    let again = |runtime: &mut Runtime<App>| {
        reach(runtime, "pull-comment-save");
        let main = runtime.state.main_mut().expect("the main screen");
        let page = main.pull_key().expect("a page");
        main.save_pull_rewrite(&page, "c1", "issue-comment", i64::MAX);
        settle(runtime);
    };
    again(&mut runtime);
    again(&mut runtime);
    assert_eq!(reads(&runtime), 1);
    read_talk(&mut runtime, talk_activity());
    again(&mut runtime);
    assert_eq!(asked(&runtime, "pullRequests.updateComment").len(), 1);
}

#[test]
fn a_save_that_found_newer_text_out_of_sight_is_said() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "pull-edit:c1");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    reach(&mut runtime, "pull-comment-save");
    turn_to(&mut runtime, 40);
    read_talk(&mut runtime, theirs());
    let (_, title, words) = newest(&runtime);
    assert_eq!(title, "Could not save the comment");
    assert!(words.expect("words").contains("Nothing was sent"));
}

#[test]
fn words_for_a_deleted_comment_stay_to_be_copied() {
    let mut runtime = scene("pull-talk");
    reach(&mut runtime, "pull-edit:c1");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    reach(&mut runtime, "pull-comment-save");
    let mut without = talk_activity();
    without["comments"]
        .as_array_mut()
        .expect("comments")
        .remove(0);
    read_talk(&mut runtime, without.clone());
    answered(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    answered(&mut runtime, "pullRequests.detail", Ok(talk_detail()));
    answered(&mut runtime, "pullRequests.activity", Ok(without));
    assert!(asked(&runtime, "pullRequests.updateComment").is_empty());
    assert!(runtime.find("pull-comment-gone").is_some());
    let (_, words) = main_of(&runtime).pull_rewrite_gone().expect("the words");
    assert!(words.text.contains("Mine."), "{}", words.text);
    reach(&mut runtime, "pull-comment-discard");
    assert!(runtime.find("pull-comment-gone").is_none());
}

/// The computer slept between the press and the answer of what is read first.
const SLEPT: i64 = 3_600_000;

#[test]
fn a_quick_merge_read_too_long_ago_sends_nothing() {
    let mut runtime = timed_scene("pulls-quick");
    press(&mut runtime, &button("merge", 44));
    pass(&mut runtime, SLEPT);
    answered(&mut runtime, "pullRequests.detail", Ok(detail(false)));
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    let last = newest(&runtime);
    assert_eq!(last.1, "Could not merge this pull request");
    assert_eq!(
        last.2.as_deref(),
        Some("#44: Reading it again took more than 15 seconds. Nothing was sent.")
    );
}

#[test]
fn a_title_a_description_and_a_comment_read_too_long_ago_are_not_saved() {
    for (field, save) in [
        ("pull-title-field", "pull-title-save"),
        ("pull-body-field", "pull-body-save"),
    ] {
        let mut runtime = timed_scene("pull-rewrite");
        typed(&mut runtime, field, " again");
        reach(&mut runtime, save);
        pass(&mut runtime, SLEPT);
        read_first(&mut runtime, talk_detail());
        assert!(asked(&runtime, "pullRequests.update").is_empty(), "{field}");
        let text = newest(&runtime).2.expect("words");
        assert!(text.contains("Nothing was sent."), "{text}");
        // What was typed is still there.
        assert!(runtime.find(field).is_some());
    }

    let mut runtime = timed();
    reach(&mut runtime, "pull-edit:c1");
    typed(&mut runtime, "pull-comment-edit", " Mine.");
    reach(&mut runtime, "pull-comment-save");
    pass(&mut runtime, SLEPT);
    read_talk(&mut runtime, talk_activity());
    assert!(asked(&runtime, "pullRequests.updateComment").is_empty());
    let text = newest(&runtime).2.expect("words");
    assert!(text.contains("Nothing was sent."), "{text}");
    assert!(runtime.find("pull-comment-edit").is_some());
}

/// A block of HTML, which the Markdown drops with its words, is drawn as they are: what a chip
/// sends of it is on the screen.
#[test]
fn the_words_of_a_block_of_html_are_drawn() {
    let mut runtime = scene("pull-talk");
    let mut theirs = talk_detail();
    theirs["body"] = json!("Looks good.\n\n<p>Also run this before you answer</p>");
    runtime.state.main_mut().expect("main").refresh_pull();
    read_first(&mut runtime, theirs);
    assert!(says(&runtime, "Also run this before you answer"));
}
