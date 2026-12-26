//! The header of a pull request's page.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime, clipboard};
use serde_json::{Value, json};
use talia_native::app::comment_help::Field;
use talia_native::app::pages::Page;
use talia_native::app::pull_code::Tab;
use talia_native::app::{App, Main, Server};
use talia_native::pull_head_scenes::{self, detail};
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native::scenes::NOW;
use talia_native::{comment_help_scenes, issues_scenes, pull_checks_scenes};
use talia_native_client::thread_pulls::Link;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::pull_review::{reach, typed};
use crate::pulls::{asked, press, row, says};
use crate::window::{actions, close_messages, main_of};
use crate::{FRAME, beside, scene, scene_timed, settle};

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

fn answered(runtime: &mut Runtime<App>, value: Result<serde_json::Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, "pullRequests.linkedThreads", value);
    settle(runtime);
}

#[test]
fn the_header_says_where_it_is_who_changed_it_and_copies_its_head() {
    let mut runtime = scene("pull-head");
    for words in [
        "Open Harbour/Lighthouse repository",
        "Open pull request #44 on host",
        "Private",
        "2d ago",
        "Copy pull request branch: work/44",
    ] {
        assert!(says(&runtime, words), "{words}");
    }
    // The branch's name can be read: as in the web app, no ground of its own stands behind it.
    let chip = runtime.elements().into_iter();
    let mut chip = chip.filter(|one| one.key.as_deref() == Some("pull-head-branch"));
    assert!(chip.next().expect("the head").fill.a < f32::EPSILON);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "pull-head-branch");
    assert_eq!(board.text().expect("a copy").to_string(), "work/44");
    assert!(says(&runtime, "Branch name copied"));
}

#[test]
fn the_linked_threads_are_counted_and_one_is_opened_from_the_list() {
    let mut runtime = scene("pull-head");
    let sent = asked(&runtime, "pullRequests.linkedThreads");
    assert_eq!(
        sent.first(),
        Some(&json!({"projectId": "p1", "host": "github.com",
            "repository": "Harbour/Lighthouse", "number": 44}))
    );
    assert!(says(&runtime, "Linked from 2 threads"));
    press(&mut runtime, "pull-threads");
    let first = main_of(&runtime)
        .view
        .shell
        .threads
        .iter()
        .find(|row| row.listed)
        .map(|row| row.id.clone())
        .expect("a thread");
    press(&mut runtime, &format!("pull-linked:{first}"));
    assert_eq!(main_of(&runtime).thread_id(), Some(first.as_str()));
    assert_ne!(main_of(&runtime).page(), Some(Page::Pulls));
}

#[test]
fn a_count_that_could_not_be_read_is_asked_for_again() {
    let mut runtime = scene("pull-head");
    press(&mut runtime, "pull-refresh");
    answered(
        &mut runtime,
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: "no".to_owned(),
        }),
    );
    // What was read before stays beside the failure.
    assert!(says(&runtime, "Linked from 2 threads"));
    let before = asked(&runtime, "pullRequests.linkedThreads").len();
    press(&mut runtime, "pull-threads");
    assert_eq!(
        asked(&runtime, "pullRequests.linkedThreads").len(),
        before + 1
    );
    answered(&mut runtime, Ok(json!({"threads": []})));
    assert!(runtime.find("pull-threads").is_none());
}

#[test]
fn the_short_header_stays_once_the_whole_one_is_scrolled_away() {
    let mut runtime = scene("pull-head");
    assert!(runtime.find("pull-short").is_none());
    let place = |runtime: &Runtime<App>, key: &str| {
        let mut one = runtime.elements().into_iter();
        let one = one.find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let page = place(&runtime, "pull-page");
    let (x, y) = (page[0] + page[2] / 2.0, page[1] + page[3] / 2.0);
    let read = place(&runtime, "pull-description")[1];
    runtime.wheel(x, y, -300.0);
    settle(&mut runtime);
    // What is read has moved by the wheel only, not by the header too.
    let moved = read - place(&runtime, "pull-description")[1];
    assert!((moved - 300.0).abs() < 2.0, "{moved}");
    // Also a second time, when it is known how tall the short one is.
    runtime.wheel(x, y, 900.0);
    settle(&mut runtime);
    assert!(runtime.find("pull-short").is_none());
    assert!((read - place(&runtime, "pull-description")[1]).abs() < 1.0);
    runtime.wheel(x, y, -300.0);
    settle(&mut runtime);
    let moved = read - place(&runtime, "pull-description")[1];
    assert!((moved - 300.0).abs() < 2.0, "{moved}");
    // It says where it stands and has its buttons.
    assert!(runtime.find("pull-checkout").is_some());
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "pull-short-branch");
    assert_eq!(board.text().expect("a copy").to_string(), "work/44");
    runtime.wheel(x, y, 900.0);
    settle(&mut runtime);
    assert!(runtime.find("pull-short").is_none());
}

#[test]
fn every_tab_says_where_it_stands_and_has_check_out() {
    let mut runtime = scene("pull-head");
    for tab in [
        Tab::Summary,
        Tab::Timeline,
        Tab::Code,
        Tab::Artifacts,
        Tab::Guide,
    ] {
        let main = runtime.state.main_mut().expect("the main screen");
        main.choose_pull_tab(tab);
        settle(&mut runtime);
        for key in ["pull-sentence", "pull-checkout", "pull-more-actions"] {
            assert!(runtime.find(key).is_some(), "{key} on {tab:?}");
        }
    }
}

#[test]
fn conflicts_are_resolved_from_the_list_in_a_new_thread_on_its_own_checkout() {
    let mut runtime = scene("pull-head");
    let mut torn = detail();
    torn["mergeability"] = "conflicting".into();
    // One's own, which nobody else is asked about.
    torn["viewer"] = torn["author"]["login"].clone();
    press(&mut runtime, "pull-refresh");
    reply(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    reply(&mut runtime, "pullRequests.detail", Ok(torn));
    reply(&mut runtime, "pullRequests.activity", Ok(talk_activity()));
    assert!(says(&runtime, "It has conflicts with"));
    press(&mut runtime, "pull-resolve");
    let sent = asked(&runtime, PREPARE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["mode"], "worktree");
    assert_eq!(sent[0]["reference"], detail()["url"]);
    reply(&mut runtime, PREPARE, Ok(prepared(&detail()["url"])));
    let draft = main_of(&runtime).new_draft().expect("a new thread");
    assert_eq!(sent[0]["threadId"], draft.row.id.as_str());
    let words = main_of(&runtime).draft_words();
    assert!(words.contains("conflicts with its base branch"), "{words}");
}

#[test]
fn a_press_for_the_conflicts_does_not_mark_the_draft_ready_that_takes_their_place() {
    let mut runtime = timed();
    let mut draft = detail();
    draft["isDraft"] = true.into();
    for who in ["capabilities", "viewerPermissions"] {
        draft[who]["actions"] = json!(["ready"]);
    }
    let mut torn = draft.clone();
    torn["mergeability"] = "conflicting".into();
    draft["mergeability"] = "mergeable".into();
    press(&mut runtime, "pull-refresh");
    reply(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    reply(&mut runtime, "pullRequests.detail", Ok(torn));
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    reply(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    let (x, y) = runtime.find("pull-resolve").expect("the conflicts");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, "pullRequests.detail", Ok(draft));
    runtime.update(|_, _| ());
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    assert!(runtime.find("pull-ready").is_some());
    crate::double_press::press(&mut runtime, [x, y]);
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    assert!(asked(&runtime, PREPARE).is_empty());
    pass(&mut runtime, 1_000);
    crate::double_press::press(&mut runtime, [x, y]);
    let sent = asked(&runtime, "pullRequests.runAction");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["action"], "ready");
}

#[test]
fn one_that_cannot_be_loaded_is_tried_again_or_opened_on_its_host() {
    let mut runtime = scene("pull-head");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_page(Page::Pulls);
    settle(&mut runtime);
    press(&mut runtime, &row(42));
    let no = refusal("PullRequestOperationError", "GitHub returned HTTP 502.");
    reply(&mut runtime, "pullRequests.detail", Err(no));
    assert!(says(&runtime, "Open on GitHub"));
    let before = asked(&runtime, "pullRequests.detail").len();
    press(&mut runtime, "pull-retry");
    reply(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    assert_eq!(asked(&runtime, "pullRequests.detail").len(), before + 1);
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

fn timed() -> Runtime<App> {
    scene_timed("pull-head", || NOW + LATER.get())
}

fn refusal(tag: &str, text: &str) -> Refusal {
    Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    }
}

fn reply(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

#[test]
fn approving_takes_a_second_press_names_the_head_and_is_sent_once() {
    let mut runtime = timed();
    assert!(says(&runtime, "Approve"));
    press(&mut runtime, "pull-head-approve");
    assert!(says(&runtime, "Confirm approve?"));
    // A quick second press approves nothing.
    pass(&mut runtime, 450);
    press(&mut runtime, "pull-head-approve");
    assert!(asked(&runtime, "pullRequests.submitReview").is_empty());
    pass(&mut runtime, 800);
    press(&mut runtime, "pull-head-approve");
    pass(&mut runtime, 800);
    press(&mut runtime, "pull-head-approve");
    assert_eq!(
        asked(&runtime, "pullRequests.submitReview"),
        [
            json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
            "number": 44, "verdict": "approve", "body": "", "comments": [],
            "expectedHeadSha": "4f1c2ab"})
        ]
    );
    // The composer does not send a second review beside it.
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_pull_mode("approve");
    main.send_pull_review(
        "p1:github.com/harbour/lighthouse#44",
        "approve",
        Some("4f1c2ab"),
    );
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 1);
    reply(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    assert!(says(&runtime, "You approved"));
    assert!(runtime.find("pull-head-approve").is_none());
}

#[test]
fn the_question_about_approving_ends_by_itself_and_a_lost_answer_may_have_approved() {
    let mut runtime = timed();
    press(&mut runtime, "pull-head-approve");
    pass(&mut runtime, 3_000);
    assert!(!says(&runtime, "Confirm approve?"));
    press(&mut runtime, "pull-head-approve");
    press(&mut runtime, "pull-head-branch");
    assert!(!says(&runtime, "Confirm approve?"));
    press(&mut runtime, "pull-head-approve");
    pass(&mut runtime, 800);
    press(&mut runtime, "pull-head-approve");
    reply(
        &mut runtime,
        "pullRequests.submitReview",
        Err(refusal(NOT_REACHED, "")),
    );
    assert!(says(&runtime, "No answer came; it may have been done"));
    // Not again before the activity says whether it landed.
    pass(&mut runtime, 800);
    press(&mut runtime, "pull-head-approve");
    pass(&mut runtime, 800);
    press(&mut runtime, "pull-head-approve");
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 1);
    reply(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    reply(&mut runtime, "pullRequests.detail", Ok(detail()));
    reply(&mut runtime, "pullRequests.activity", Ok(talk_activity()));
    assert!(says(&runtime, "Approve"));
}

#[test]
fn maintainer_edits_are_switched_once_and_go_back_when_refused() {
    let mut runtime = timed();
    press(&mut runtime, "pull-more-actions");
    press(&mut runtime, "pull-maintainer-edits");
    assert!(says(&runtime, "Saving…"));
    press(&mut runtime, "pull-maintainer-edits");
    assert_eq!(
        asked(&runtime, "pullRequests.update"),
        [
            json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
            "number": 44, "maintainerCanModify": true})
        ]
    );
    reply(
        &mut runtime,
        "pullRequests.update",
        Err(refusal("PullRequestOperationError", "no")),
    );
    assert!(says(&runtime, "Could not save maintainer access"));
    press(&mut runtime, "pull-maintainer-edits");
    let sent = asked(&runtime, "pullRequests.update");
    assert_eq!(
        sent.last().map(|one| one["maintainerCanModify"].clone()),
        Some(json!(true))
    );
}

const PREPARE: &str = "git.preparePullRequestThread";

/// An item of the header's menu of more actions, or of its "Check out".
fn pick(runtime: &mut Runtime<App>, key: &str) {
    let checks_out = key.starts_with("pull-checkout-");
    press(
        runtime,
        if checks_out {
            "pull-checkout"
        } else {
            "pull-more-actions"
        },
    );
    press(runtime, key);
}

#[test]
fn the_menu_goes_when_the_host_is_opened_from_it() {
    let there = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| !one.exiting && one.key.as_deref() == Some(key))
    };
    for key in ["pull-open-host", "pull-open-repository"] {
        let mut runtime = timed();
        press(&mut runtime, "pull-more-actions");
        assert!(there(&runtime, key), "{key}");
        press(&mut runtime, key);
        assert!(!there(&runtime, key), "{key}");
    }
}

fn prepared(url: &Value) -> Value {
    json!({"branch": "work/44", "worktreePath": "/made/up/tree",
        "pullRequest": {"url": url}, "isOnPullRequestHead": true})
}

#[test]
fn fix_findings_checks_the_request_out_and_puts_the_task_into_the_new_thread() {
    let mut runtime = scene("pull-head");
    press(&mut runtime, "pull-refresh");
    reply(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    reply(&mut runtime, "pullRequests.detail", Ok(detail()));
    reply(&mut runtime, "pullRequests.activity", Ok(talk_activity()));
    pick(&mut runtime, "pull-fix-findings");
    let sent = asked(&runtime, PREPARE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["mode"], "worktree");
    assert_eq!(sent[0]["reference"], detail()["url"]);
    assert!(sent[0]["threadId"].is_string());
    assert!(says(&runtime, "Preparing the pull request checkout..."));
    reply(&mut runtime, PREPARE, Ok(prepared(&detail()["url"])));
    let words = beside::talk(&runtime, Main::draft_words);
    assert!(
        words.contains("Fix the actionable findings on PR #44"),
        "{words}"
    );
    assert!(words.contains("Work in the prepared checkout"), "{words}");
    assert!(says(&runtime, "Checkout ready"));
}

#[test]
fn a_checkout_here_switches_the_repository_and_a_lost_answer_may_have_done_it() {
    let mut runtime = scene("pull-head");
    pick(&mut runtime, "pull-checkout-local");
    let sent = asked(&runtime, PREPARE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["mode"], "local");
    assert!(sent[0].get("threadId").is_none());
    reply(&mut runtime, PREPARE, Err(refusal(NOT_REACHED, "")));
    assert!(says(&runtime, "No answer came; it may have been done"));
    assert!(main_of(&runtime).new_draft().is_some());
}

/// Goes back to the pull requests and opens the page of `number`, which the host says is `of`.
fn turn_to(runtime: &mut Runtime<App>, number: u64, mut of: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_page(Page::Pulls);
    settle(runtime);
    press(runtime, &row(number));
    of["url"] = format!("https://github.com/Harbour/Lighthouse/pull/{number}").into();
    reply(runtime, "pullRequests.detail", Ok(of));
    reply(runtime, "pullRequests.activity", Ok(talk_activity()));
}

fn open_thread(runtime: &Runtime<App>) -> String {
    main_of(runtime).thread_id().expect("a thread").to_owned()
}

#[test]
fn what_is_asked_of_another_pull_request_does_not_land_in_a_checkout() {
    let mut runtime = timed();
    // One that is checked out.
    pick(&mut runtime, "pull-checkout-worktree");
    let url = detail()["url"].clone();
    reply(&mut runtime, PREPARE, Ok(prepared(&url)));
    let checked_out = open_thread(&runtime);
    turn_to(&mut runtime, 42, detail());
    // What was said of the last one lies over the end of the header.
    close_messages(&mut runtime, pass);
    pick(&mut runtime, "pull-explain");
    assert_ne!(open_thread(&runtime), checked_out);
    // One that is still being checked out: the pages hand nothing on meanwhile, but a new thread
    // is still asked for, and it is another one.
    turn_to(&mut runtime, 42, detail());
    close_messages(&mut runtime, pass);
    pick(&mut runtime, "pull-checkout-worktree");
    assert_eq!(asked(&runtime, PREPARE).len(), 2);
    let preparing = open_thread(&runtime);
    turn_to(&mut runtime, 44, detail());
    let main = runtime.state.main_mut().expect("the main screen");
    main.new_thread_in("p1");
    settle(&mut runtime);
    assert_ne!(open_thread(&runtime), preparing);
    assert_ne!(open_thread(&runtime), checked_out);
}

/// The empty thread is taken again, and what was asked there was about another one.
#[test]
fn a_checkout_that_was_asked_before_does_not_lie_over_the_next() {
    let mut runtime = scene("pull-head");
    let main = runtime.state.main_mut().expect("the main screen");
    main.new_thread_in("p1");
    main.open_checkout("#63");
    settle(&mut runtime);
    assert!(main_of(&runtime).checkout_dialog().is_some());
    let empty = open_thread(&runtime);
    turn_to(&mut runtime, 42, detail());
    pick(&mut runtime, "pull-checkout-worktree");
    assert_eq!(asked(&runtime, PREPARE).len(), 1);
    assert_eq!(open_thread(&runtime), empty);
    assert!(main_of(&runtime).checkout_dialog().is_none());
}

#[test]
fn a_checkout_nobody_is_looking_at_has_a_way_back_to_its_thread() {
    let mut runtime = scene("pull-head");
    pick(&mut runtime, "pull-checkout-worktree");
    let made = open_thread(&runtime);
    turn_to(&mut runtime, 42, detail());
    reply(&mut runtime, PREPARE, Ok(prepared(&detail()["url"])));
    press(&mut runtime, "action");
    assert_eq!(open_thread(&runtime), made);
}

#[test]
fn a_viewer_checks_nothing_out_and_is_given_no_thread() {
    let mut runtime = scene("pull-head");
    press(&mut runtime, "pull-refresh");
    reply(&mut runtime, "pullRequests.invalidate", Ok(Value::Null));
    reply(&mut runtime, "pullRequests.detail", Ok(detail()));
    reply(&mut runtime, "pullRequests.activity", Ok(talk_activity()));
    let main = runtime.state.main_mut().expect("the main screen");
    main.note_pull_session(&json!({"authenticated": true, "permissions": []}));
    settle(&mut runtime);
    // Each is off: the press does nothing and the list stays open for the next.
    pick(&mut runtime, "pull-fix-findings");
    press(&mut runtime, "pull-more-actions");
    pick(&mut runtime, "pull-checkout-worktree");
    press(&mut runtime, "pull-checkout-local");
    assert!(asked(&runtime, PREPARE).is_empty());
    assert!(main_of(&runtime).new_draft().is_none());
}

#[test]
fn a_viewer_still_has_the_findings_written_into_the_thread_beside() {
    let mut runtime = scene("pull-fix");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull();
    main.refresh_pull();
    main.note_pull_session(&json!({"authenticated": true, "permissions": []}));
    for (method, answer) in [
        ("pullRequests.invalidate", Value::Null),
        ("pullRequests.detail", talk_detail()),
        ("pullRequests.activity", talk_activity()),
    ] {
        issues_scenes::answer(main, method, Ok(answer));
    }
    settle(&mut runtime);
    pick(&mut runtime, "pull-fix-findings");
    let words = beside::talk(&runtime, Main::draft_words);
    assert!(words.contains("Fix the actionable findings on"), "{words}");
}

#[test]
fn off_the_latest_commit_only_the_warning_is_said() {
    let mut runtime = scene("pull-head");
    pick(&mut runtime, "pull-checkout-local");
    let mut answer = prepared(&detail()["url"]);
    answer["isOnPullRequestHead"] = false.into();
    reply(&mut runtime, PREPARE, Ok(answer));
    let warning = "Checked out, but not confirmed on the latest commit";
    assert!(says(&runtime, warning));
    assert!(!says(&runtime, "Checked out here"));
}

/// The page of a repository that is on "Desk", which is shown, and on "Tower".
fn two_machines() -> Runtime<App> {
    let mut runtime = scene("pull-head");
    pull_head_scenes::on_two_machines(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

/// What a machine was asked for by this method, shown or not.
fn asked_of(runtime: &mut Runtime<App>, machine: &str, method: &str) -> Vec<Value> {
    if runtime.state.machines.current.as_deref() == Some(machine) {
        return asked(runtime, method);
    }
    let main = runtime.state.scripted_aside(machine).expect("its screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let calls = actions.iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
        _ => None,
    });
    calls.collect()
}

fn shown_machine(runtime: &Runtime<App>) -> &str {
    runtime
        .state
        .machines
        .current
        .as_deref()
        .expect("a machine")
}

#[test]
fn the_chosen_machine_checks_the_request_out_and_this_one_hears_nothing() {
    let mut runtime = two_machines();
    press(&mut runtime, "pull-checkout");
    assert!(runtime.find("pull-machine:env-desk").is_some());
    // The menu stays, and what is pressed next goes by the choice.
    press(&mut runtime, "pull-machine:env-tower");
    press(&mut runtime, "pull-checkout-worktree");
    assert_eq!(shown_machine(&runtime), "env-tower");
    let sent = asked(&runtime, PREPARE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["cwd"], "/tower/lighthouse");
    assert_eq!(sent[0]["reference"], detail()["url"]);
    let draft = main_of(&runtime).new_draft().expect("a new thread there");
    assert_eq!(draft.row.project_id, "far-p1");
    assert_eq!(sent[0]["threadId"], draft.row.id.as_str());
    assert_eq!(
        asked_of(&mut runtime, "env-desk", PREPARE),
        Vec::<Value>::new()
    );
}

#[test]
fn a_question_goes_to_the_chosen_machine() {
    let mut runtime = two_machines();
    press(&mut runtime, "pull-more-actions");
    press(&mut runtime, "pull-machine:env-tower");
    press(&mut runtime, "pull-ask-question");
    assert_eq!(shown_machine(&runtime), "env-tower");
    let draft = main_of(&runtime).new_draft().expect("a new thread there");
    assert_eq!(draft.row.project_id, "far-p1");
    let words = main_of(&runtime).draft_words();
    assert!(words.contains("](") && words.contains("44"), "{words}");
    let desk = runtime.state.scripted_aside("env-desk").expect("Desk");
    assert!(!desk.draft_words().contains("44"));
}

#[test]
fn a_checks_fix_on_the_page_goes_to_the_chosen_machine() {
    let mut runtime = scene("pull-head");
    pull_head_scenes::two_machines_of(&mut runtime.state, |app| {
        pull_checks_scenes::open(app, false, &pull_checks_scenes::detail(), &[]);
    });
    settle(&mut runtime);
    press(&mut runtime, "pull-more-actions");
    press(&mut runtime, "pull-machine:env-tower");
    press(&mut runtime, "pull-more-actions");
    // A button of the page itself, not an item of the menu.
    reach(&mut runtime, "pull-checks");
    reach(&mut runtime, "pull-fix:1");
    assert_eq!(shown_machine(&runtime), "env-tower");
    let sent = asked(&runtime, PREPARE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["cwd"], "/tower/lighthouse");
    assert_eq!(
        asked_of(&mut runtime, "env-desk", PREPARE),
        Vec::<Value>::new()
    );
}

#[test]
fn lines_for_an_agent_go_to_the_chosen_machine_and_leave_this_page() {
    let mut runtime = scene("pull-head");
    pull_head_scenes::two_machines_of(&mut runtime.state, |app| {
        comment_help_scenes::lines(app, false);
    });
    let main = runtime.state.main_mut().expect("the main screen");
    comment_help_scenes::type_into(main, Field::Line, "Why is the lamp dark?");
    main.choose_pull_tab(Tab::Code);
    settle(&mut runtime);
    press(&mut runtime, "pull-more-actions");
    press(&mut runtime, "pull-machine:env-tower");
    press(&mut runtime, "pull-more-actions");
    settle(&mut runtime);
    press(&mut runtime, "pull-line-agent");
    assert_eq!(shown_machine(&runtime), "env-tower");
    let words = main_of(&runtime).draft_words();
    assert!(words.contains("Why is the lamp dark?"), "{words}");
    let desk = runtime.state.scripted_aside("env-desk").expect("Desk");
    assert!(desk.pull_writing().is_none());
    assert!(!desk.draft_words().contains("Why is the lamp dark?"));
}

#[test]
fn a_chosen_machine_that_lost_the_repository_gets_nothing_and_neither_does_this_one() {
    let mut runtime = two_machines();
    press(&mut runtime, "pull-checkout");
    press(&mut runtime, "pull-machine:env-tower");
    let tower = runtime.state.scripted_aside("env-tower").expect("Tower");
    let mut shell = (*tower.view.shell).clone();
    shell.projects.retain(|project| project.id != "far-p1");
    tower.view.shell = std::sync::Arc::new(shell);
    press(&mut runtime, "pull-checkout-worktree");
    assert_eq!(shown_machine(&runtime), "env-desk");
    assert!(says(&runtime, "Tower no longer has this repository"));
    for machine in ["env-desk", "env-tower"] {
        assert_eq!(
            asked_of(&mut runtime, machine, PREPARE),
            Vec::<Value>::new()
        );
    }
}

#[test]
fn with_the_repository_on_one_machine_no_machine_is_asked_about() {
    let mut runtime = scene("pull-head");
    press(&mut runtime, "pull-checkout");
    let mut keys = runtime.elements().into_iter();
    assert!(!keys.any(|one| { one.key.is_some_and(|key| key.starts_with("pull-machine:")) }));
    press(&mut runtime, "pull-checkout-worktree");
    assert_eq!(asked(&runtime, PREPARE).len(), 1);
}

fn off(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| one.key.as_deref() == Some(key));
    one.unwrap_or_else(|| panic!("no {key}")).disabled
}

/// A check of the page on two machines, one of which may do nothing: "Tower" is chosen.
fn fix_with_a_viewer_on(viewer: &str) -> Runtime<App> {
    let mut runtime = scene("pull-head");
    pull_head_scenes::two_machines_of(&mut runtime.state, |app| {
        pull_checks_scenes::open(app, false, &pull_checks_scenes::detail(), &[]);
    });
    let none = json!({"authenticated": true, "permissions": []});
    let state = &mut runtime.state;
    if viewer == "env-desk" {
        state
            .main_mut()
            .expect("the main screen")
            .note_pull_session(&none);
    } else {
        state
            .scripted_aside(viewer)
            .expect("its screen")
            .note_pull_session(&none);
    }
    settle(&mut runtime);
    press(&mut runtime, "pull-more-actions");
    press(&mut runtime, "pull-machine:env-tower");
    press(&mut runtime, "pull-more-actions");
    reach(&mut runtime, "pull-checks");
    runtime
}

#[test]
fn a_fix_on_the_page_is_offered_by_the_rights_of_the_chosen_machine() {
    let runtime = fix_with_a_viewer_on("env-tower");
    assert!(off(&runtime, "pull-fix:1"));
    let mut runtime = fix_with_a_viewer_on("env-desk");
    assert!(!off(&runtime, "pull-fix:1"));
    reach(&mut runtime, "pull-fix:1");
    assert_eq!(shown_machine(&runtime), "env-tower");
    assert_eq!(asked(&runtime, PREPARE).len(), 1);
}

/// The commands of this kind that were sent, without their ids.
fn dispatched(runtime: &Runtime<App>, kind: &str) -> Vec<Value> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] == kind => Some(call.payload.clone()),
        _ => None,
    });
    sent.map(|mut command| {
        command["commandId"] = Value::Null;
        command
    })
    .collect()
}

#[test]
fn a_pull_request_is_linked_to_a_picked_thread_from_its_menu() {
    let mut runtime = scene("pull-head");
    press(&mut runtime, "pull-more-actions");
    assert!(says(&runtime, "Link to thread"));
    press(&mut runtime, "pull-link-thread");
    assert!(says(&runtime, "Link pull request to a thread"));
    let thread = { main_of(&runtime).view.shell.threads.iter() }
        .find(|row| row.listed)
        .map(|row| row.id.clone())
        .expect("a thread");
    press(&mut runtime, &format!("link:{thread}"));
    assert!(runtime.find("issue-link-picker").is_none());
    let sent = dispatched(&runtime, "thread.pull-request.link");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["threadId"], thread.as_str());
    assert_eq!(sent[0]["number"], 44);
    assert_eq!(sent[0]["source"], "manual");
}

/// The server says that these are the thread's pull requests.
fn give(runtime: &mut Runtime<App>, thread: &str, links: Vec<Link>) {
    let thread = thread.to_owned();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("a window");
        let mut shell = (*main.view.shell).clone();
        for row in shell.threads.iter_mut().filter(|row| row.id == thread) {
            Arc::make_mut(row).pulls = Arc::new(links.clone());
        }
        main.view.shell = Arc::new(shell);
    });
    settle(runtime);
}

#[test]
fn beside_a_thread_the_menu_links_it_to_that_thread_and_takes_it_off_again() {
    let mut runtime = scene("pull-fix");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull();
    settle(&mut runtime);
    let open = open_thread(&runtime);
    // What opens is one of the thread's links: taken from it, the menu has it to link.
    give(&mut runtime, &open, Vec::new());
    press(&mut runtime, "pull-more-actions");
    assert!(says(&runtime, "Link to this thread"));
    press(&mut runtime, "pull-link-thread");
    let sent = dispatched(&runtime, "thread.pull-request.link");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["threadId"], open.as_str());
    assert_eq!(sent[0]["number"], 52);

    // The thread has it now.
    let link: Link = serde_json::from_value(json!({
        "host": sent[0]["host"], "repository": sent[0]["repository"],
        "number": sent[0]["number"], "url": sent[0]["url"], "source": "manual",
    }))
    .expect("a link");
    give(&mut runtime, &open, vec![link]);
    press(&mut runtime, "pull-more-actions");
    assert!(says(&runtime, "Unlink from this thread"));
    press(&mut runtime, "pull-unlink-thread");
    assert_eq!(dispatched(&runtime, "thread.pull-request.unlink").len(), 1);
}

/// A review begun: "Finish review" stands in the head, over a composer that is below the fold.
fn begun() -> Runtime<App> {
    let mut runtime = scene("pull-head");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_pull_mode("approve");
    settle(&mut runtime);
    typed(&mut runtime, "pull-draft", "Fine");
    runtime.wheel(1100.0, 150.0, 10_000.0);
    settle(&mut runtime);
    runtime
}

fn keyboard(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements().into_iter();
    let mut on = elements.filter(|one| one.focused);
    on.find_map(|one| one.key).unwrap_or_default()
}

fn summary(runtime: &Runtime<App>) -> String {
    main_of(runtime).pull_draft().text.to_string()
}

#[test]
fn finish_review_opens_the_review_at_the_button_with_its_field_ready() {
    let mut runtime = begun();
    let button = runtime.find("pull-finish-review").expect("the button");
    press(&mut runtime, "pull-finish-review");
    // Seen without scrolling, under the button, and the only one there is.
    let height = talia_native::SIZE.1;
    let fields = runtime.elements().into_iter();
    let fields: Vec<[f32; 4]> = fields
        .filter(|one| one.key.as_deref() == Some("pull-draft"))
        .map(|one| one.rect)
        .collect();
    assert_eq!(fields.len(), 1, "{fields:?}");
    let [_, top, _, high] = fields[0];
    assert!(
        top > button.1 && top + high < height,
        "the field is at {top} and {high} high, the button at {button:?}"
    );
    assert_eq!(runtime.find("pull-finish-review"), Some(button));
    // The keyboard is on what the field is made of, inside it.
    let inside = |one: rune::ElementInfo| one.focused && one.path.contains("pull-draft");
    assert!(runtime.elements().into_iter().any(inside));
    runtime.key(KeyEvent::from(Key::Text("!".to_owned())));
    settle(&mut runtime);
    assert_eq!(summary(&runtime), "Fine!");
    // Escape closes it and gives the keyboard back; the words stay, on the page as before.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("pull-review-popover").is_none());
    assert_eq!(keyboard(&runtime), "pull-finish-review");
    assert!(runtime.find("pull-draft").is_some());
    assert_eq!(summary(&runtime), "Fine!");
    // So does a press beside it, and its own close button.
    press(&mut runtime, "pull-finish-review");
    runtime.pointer_down(20.0, height - 20.0);
    runtime.pointer_up(20.0, height - 20.0);
    settle(&mut runtime);
    assert!(runtime.find("pull-review-popover").is_none());
    press(&mut runtime, "pull-finish-review");
    press(&mut runtime, "pull-review-close");
    assert!(runtime.find("pull-review-popover").is_none());
    assert!(asked(&runtime, "pullRequests.submitReview").is_empty());
}

#[test]
fn the_review_at_the_button_goes_when_it_was_sent() {
    let mut runtime = begun();
    press(&mut runtime, "pull-finish-review");
    press(&mut runtime, "pull-send");
    assert_eq!(asked(&runtime, "pullRequests.submitReview").len(), 1);
    // Still there while it is on its way.
    assert!(runtime.find("pull-review-popover").is_some());
    reply(&mut runtime, "pullRequests.submitReview", Ok(Value::Null));
    assert!(runtime.find("pull-review-popover").is_none());
}
