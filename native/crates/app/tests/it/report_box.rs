//! The report box: an agent writes, a person reads and files by one press, and nothing is lost.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::report_box_scenes::{READY, accounts, at_a_limit, checked, ended};
use talia_native_client::report_box::{CHECK, LOOK, SEND, THREAD, WRITING, words};
use talia_native_client::requests::Decision;
use talia_native_client::{Action, Call, Event, Refusal, Store};

use crate::window::{actions, main_of};
use crate::{FRAME, scene, scene_in, settle};

pub(crate) const LAUNCH: &str = "orchestration.launchThread";
const PERSIST: &str = "assets.persistChatAttachments";
pub(crate) const WORDS: &str =
    "The send button stays grey when I paste a picture and write nothing.";

pub(crate) fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Call)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
        .collect()
}

pub(crate) fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let number = asked(runtime, method).last().expect("a call").0;
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

/// A press that is not the second of a double one.
pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..90 {
        runtime.frame(FRAME);
    }
    runtime.click(key);
    settle(runtime);
}

pub(crate) fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

pub(crate) fn there(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

pub(crate) fn said(runtime: &Runtime<App>) -> String {
    let words = runtime.elements().into_iter().filter_map(|one| one.text);
    words.collect::<Vec<_>>().join("\n")
}

pub(crate) fn looked() -> Value {
    json!({"repository": "talialabs/talia", "version": "0.1.0", "system": "macos aarch64",
        "issues": [{"number": 12, "title": "The list is empty"}]})
}

fn refused(why: &str) -> Refusal {
    Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: why.to_owned(),
    }
}

/// With a server that has an agent and a folder for threads without a project.
pub(crate) fn writing() -> Runtime<App> {
    let mut runtime = scene("report-writing");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(
        &json!({"scratchWorkspaceRoot": "/home/keeper/scratch", "settings": {},
        "providers": [{"instanceId": "claudeAgent", "driver": "claudeAgent", "models": [{"slug": "claude-opus-5-5"}]}]}),
    );
    settle(&mut runtime);
    runtime
}

#[test]
fn what_is_written_goes_to_an_agent_that_only_reads() {
    let mut runtime = writing();
    press(&mut runtime, "report-send");
    assert!(!there(&runtime, "report-box"), "the box closes at once");
    assert!(main_of(&runtime).pictures_for(WRITING).is_empty());
    answer(&mut runtime, LOOK, Ok(looked()));
    answer(
        &mut runtime,
        "projects.ensureScratch",
        Ok(json!({"projectId": "scratch"})),
    );
    answer(
        &mut runtime,
        PERSIST,
        Ok(
            json!({"attachments": [{"id": "a1", "type": "image", "name": "a.png", "mimeType": "image/png", "sizeBytes": 8}]}),
        ),
    );
    let launches = asked(&runtime, LAUNCH);
    let [(_, call)] = &launches[..] else {
        panic!("one launch, not {}", launches.len());
    };
    let payload = &call.payload;
    assert!(
        payload["threadId"]
            .as_str()
            .expect("an id")
            .starts_with(THREAD)
    );
    assert_eq!(payload["runtimeMode"], "approval-required");
    assert_eq!(
        payload["generateTitle"], false,
        "no title is made of the words"
    );
    assert_eq!(payload["projectId"], "scratch");
    let message = &payload["initialMessage"];
    assert_eq!(message["attachments"][0]["id"], "a1");
    let text = message["text"].as_str().expect("a text");
    assert_eq!(words(text), Some(WORDS));
    assert!(text.contains("#12 The list is empty"));
    assert!(asked(&runtime, SEND).is_empty());
    answer(&mut runtime, LAUNCH, Ok(json!({})));
    assert_eq!(main_of(&runtime).reports_under_way().len(), 2);
}

#[test]
fn a_start_that_fails_brings_everything_back_and_says_why() {
    for method in [LOOK, "projects.ensureScratch", PERSIST, LAUNCH] {
        let mut runtime = writing();
        press(&mut runtime, "report-send");
        let steps = [
            (LOOK, looked()),
            ("projects.ensureScratch", json!({"projectId": "scratch"})),
            (PERSIST, json!({"attachments": []})),
        ];
        for (step, good) in steps.into_iter().take_while(|(step, _)| *step != method) {
            answer(&mut runtime, step, Ok(good));
        }
        answer(&mut runtime, method, Err(refused("The disk is full.")));
        press(&mut runtime, "report-button");
        assert_eq!(main_of(&runtime).report_words().text, WORDS, "{method}");
        assert_eq!(main_of(&runtime).pictures_for(WRITING).len(), 1, "{method}");
        assert!(
            said(&runtime).contains("Not sent. The disk is full."),
            "{method}"
        );
    }
}

#[test]
fn an_older_server_is_said_to_be_one() {
    // One that answers every path with the web app, and one that does not know the path.
    let unknown = Refusal {
        tag: String::new(),
        text: "The server answered with 404 Not Found.".to_owned(),
    };
    for old in [Ok(json!("<html>")), Err(unknown)] {
        let mut runtime = writing();
        press(&mut runtime, "report-send");
        answer(&mut runtime, LOOK, old);
        press(&mut runtime, "report-button");
        assert!(said(&runtime).contains("Update it."));
        assert_eq!(main_of(&runtime).report_words().text, WORDS);
    }
}

#[test]
fn the_exact_text_in_view_is_filed_by_one_press_of_a_person() {
    let mut runtime = scene("report-ready");
    let public = main_of(&runtime).report_shown().expect("a report").public();
    assert!(public.body.starts_with("### Kind\n\nSomething is wrong\n"));
    let words = said(&runtime);
    assert!(
        words.contains(&public.title) && words.contains(&public.body),
        "{words}"
    );
    assert!(asked(&runtime, SEND).is_empty(), "nothing goes by itself");
    press(&mut runtime, "report-file");
    press(&mut runtime, "report-file");
    let sent = asked(&runtime, SEND);
    let [(_, call)] = &sent[..] else {
        panic!("one call, not {}", sent.len());
    };
    assert_eq!(
        call.payload,
        json!({"id": "1", "title": public.title, "body": public.body})
    );
    assert!(!call.asks_again(), "never sent twice by itself");
    let issue = "https://github.example/talialabs/talia/issues/8";
    answer(
        &mut runtime,
        SEND,
        Ok(json!({"sent": true, "issue": issue})),
    );
    assert!(there(&runtime, "report-issue") && !there(&runtime, "report-file"));
    assert!(said(&runtime).contains(issue));
    // Seen, it is done with.
    press(&mut runtime, "report-button");
    assert!(main_of(&runtime).reports_under_way().is_empty());
}

#[test]
fn what_is_private_is_not_filed() {
    let mut runtime = scene("report-blocked");
    assert!(said(&runtime).contains("Rocket Launchpad, ada@hooli.example"));
    press(&mut runtime, "report-file");
    assert!(asked(&runtime, SEND).is_empty());
    // Changed, the server looks at it again.
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_checked(READY, Ok(checked(&[], &["Zorblatt"])));
    settle(&mut runtime);
    press(&mut runtime, "report-file");
    assert_eq!(
        asked(&runtime, SEND).len(),
        1,
        "a doubtful word is the person's to judge"
    );
}

#[test]
fn without_a_sign_in_the_text_stays_and_github_has_a_page() {
    let mut runtime = scene("report-ready");
    let before = main_of(&runtime).report_shown().expect("a report").public();
    press(&mut runtime, "report-file");
    let why = json!({"sent": false, "why": "Sign in to GitHub first.",
        "page": "https://github.com/talialabs/talia/issues/new?title=x"});
    answer(&mut runtime, SEND, Ok(why));
    assert!(said(&runtime).contains("Sign in to GitHub first."));
    assert!(there(&runtime, "report-page"));
    let report = main_of(&runtime).report_shown().expect("a report");
    assert_eq!(report.public(), before);
}

/// As `talia-report-sender` answers a sign-in that is not the desktop app's.
pub(crate) fn not_the_app() -> Refusal {
    Refusal {
        tag: "ReportsForbiddenError".to_owned(),
        text: "Reports are sent by a press in talia's desktop app, and by nothing else.".to_owned(),
    }
}

#[test]
fn a_sign_in_that_may_not_report_is_told_what_to_do_and_loses_no_words() {
    let mut runtime = writing();
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .environment = "Desk".to_owned();
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Err(not_the_app()));
    press(&mut runtime, "report-button");
    let words = said(&runtime);
    assert!(words.contains("Not sent. The sign-in that this app has on Desk"));
    assert!(words.contains("Run “talia pair” there."), "{words}");
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
    assert_eq!(main_of(&runtime).pictures_for(WRITING).len(), 1);
    // Paired again, with the box still open.
    runtime.update(|app, _| app.replace_scripted());
    settle(&mut runtime);
    assert!(!said(&runtime).contains("talia pair"));
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
}

#[test]
fn a_text_that_may_not_be_filed_from_here_stays_and_says_once_what_to_do() {
    let mut runtime = scene("report-ready");
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .environment = "Desk".to_owned();
    let before = main_of(&runtime).report_shown().expect("a report").public();
    press(&mut runtime, "report-file");
    answer(&mut runtime, SEND, Err(not_the_app()));
    answer(&mut runtime, CHECK, Err(not_the_app()));
    let words = said(&runtime);
    assert_eq!(
        words.matches("Run “talia pair” there.").count(),
        1,
        "{words}"
    );
    let report = main_of(&runtime).report_shown().expect("a report");
    assert_eq!(report.public(), before);
    runtime.update(|app, _| app.replace_scripted());
    let report = main_of(&runtime).report_shown().expect("a report");
    assert!(report.failure().is_none());
    assert_eq!(report.public(), before);
}

/// The scratch folder is there: the next thing would be the launch.
fn up_to_the_launch(used: u8) -> Runtime<App> {
    let mut runtime = writing();
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&accounts(used));
    main.report_tick(talia_native::scenes::NOW);
    settle(&mut runtime);
    press(&mut runtime, "report-send");
    answer(&mut runtime, LOOK, Ok(looked()));
    answer(
        &mut runtime,
        "projects.ensureScratch",
        Ok(json!({"projectId": "scratch"})),
    );
    runtime
}

#[test]
fn a_report_is_written_with_an_account_that_has_room() {
    let mut runtime = up_to_the_launch(40);
    answer(&mut runtime, PERSIST, Ok(json!({"attachments": []})));
    let (_, call) = asked(&runtime, LAUNCH).pop().expect("a launch");
    assert_eq!(call.payload["modelSelection"]["instanceId"], "spare");
}

#[test]
fn without_room_on_any_account_nothing_starts_and_all_is_in_the_box_again() {
    let mut runtime = up_to_the_launch(100);
    assert!(asked(&runtime, LAUNCH).is_empty() && asked(&runtime, PERSIST).is_empty());
    press(&mut runtime, "report-button");
    let words = said(&runtime);
    assert!(words.contains("No account on this server that can write reports has room now."));
    // The second one's, which is the earlier.
    assert!(
        words.contains("The first one resets tomorrow at"),
        "{words}"
    );
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
    assert_eq!(main_of(&runtime).pictures_for(WRITING).len(), 1);
}

/// The messages that were sent to the thread of a report.
fn sent_again(runtime: &Runtime<App>) -> Vec<Value> {
    let calls = asked(runtime, "orchestration.dispatchCommand").into_iter();
    calls
        .map(|(_, call)| call.payload)
        .filter(|payload| payload["threadId"] == READY)
        .collect()
}

#[test]
fn an_account_that_reached_its_limit_gives_the_report_to_another_one() {
    let mut runtime = scene("report-other-account");
    assert!(said(&runtime).contains("“Try again” goes on with another one."));
    press(&mut runtime, "report-again");
    let sent = sent_again(&runtime);
    let [message] = &sent[..] else {
        panic!("one message, not {}", sent.len());
    };
    assert_eq!(message["modelSelection"]["instanceId"], "spare");
    assert_eq!(message["retryOfRunId"], "r1");
    // All that was written, as the other account has seen nothing.
    let text = message["text"].as_str().expect("a text");
    assert_eq!(words(text), Some(WORDS));
    assert!(said(&runtime).contains("An agent is writing the issue."));
    // The server does not take it.
    let refusal = refused("The thread is gone.");
    answer(&mut runtime, "orchestration.dispatchCommand", Err(refusal));
    assert!(said(&runtime).contains("Not sent. The thread is gone."));
    press(&mut runtime, "report-again");
    assert_eq!(sent_again(&runtime).len(), 2);
}

#[test]
fn a_report_is_not_sent_twice_while_the_new_turn_has_yet_to_begin() {
    let mut runtime = scene("report-other-account");
    // Words in the field of the thread itself are not the box's.
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_draft(READY, "My own words".into());
    press(&mut runtime, "report-again");
    let method = "orchestration.dispatchCommand";
    for answered in [false, true] {
        if answered {
            answer(&mut runtime, method, Ok(json!({"sequence": 2})));
        }
        let main = runtime.state.main_mut().expect("the main screen");
        main.report_tick(talia_native::scenes::NOW);
        main.answer_report(READY);
        assert_eq!(sent_again(&runtime).len(), 1, "{answered}");
    }
}

#[test]
fn a_lost_answer_is_not_called_not_sent() {
    let mut runtime = scene("report-other-account");
    press(&mut runtime, "report-again");
    let lost = Refusal {
        tag: talia_native_client::NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    };
    answer(&mut runtime, "orchestration.dispatchCommand", Err(lost));
    assert!(said(&runtime).contains("It is not known whether this was sent."));
    assert!(!said(&runtime).contains("Not sent."));
}

#[test]
fn a_limit_without_an_end_can_be_tried_again_with_the_only_account() {
    let mut runtime = scene("report-other-account");
    let mut one = accounts(40);
    let providers = one["providers"].as_array_mut().expect("the accounts");
    providers.truncate(1);
    // Read before the refusal.
    providers[0]["usageLimits"]["checkedAt"] = "2026-12-21T10:00:00.000Z".into();
    providers[0]["usageLimits"]["windows"][0]["usedPercent"] = 40.into();
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&one);
    main.show_report_thread_of(READY, at_a_limit());
    settle(&mut runtime);
    assert!(said(&runtime).contains("reached a limit and did not say until when"));
    press(&mut runtime, "report-again");
    assert_eq!(sent_again(&runtime).len(), 1);
}

#[test]
fn without_another_account_the_box_says_when_there_is_room() {
    let mut runtime = scene("report-no-room");
    let words = said(&runtime);
    assert!(words.contains("No account on this server that can write reports has room now."));
    assert!(
        words.contains("The first one resets tomorrow at"),
        "{words}"
    );
    press(&mut runtime, "report-again");
    assert!(sent_again(&runtime).is_empty());
    // One has room now.
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&accounts(0));
    settle(&mut runtime);
    press(&mut runtime, "report-again");
    assert_eq!(sent_again(&runtime).len(), 1);
}

#[test]
fn another_failure_is_said_with_the_agents_own_words() {
    let mut runtime = scene("report-other-account");
    let mut fails = |error: &str| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.show_report_thread_of(READY, ended(error));
        settle(&mut runtime);
        said(&runtime)
    };
    assert!(fails("The sign-in has ended.").contains("The agent stopped: The sign-in has ended."));
    let long = fails(&"word ".repeat(100));
    assert!(long.contains("word…") && !long.contains(&"word ".repeat(50)));
    assert!(fails("").contains("The agent ended without a text for the issue."));
}

/// What an agent asks to do is declined, so it can only read.
#[test]
fn an_agent_that_asks_for_more_is_told_no() {
    let runtime = scene("report-greedy");
    let declined = actions(&runtime).iter().any(|action| {
        matches!(action, Action::Decide { thread, decision: Decision::Decline, .. }
            if thread == READY)
    });
    assert!(declined);
}

#[test]
fn a_question_is_answered_in_the_box() {
    let mut runtime = scene("report-asks");
    assert!(said(&runtime).contains("Which button stayed grey"));
    runtime.click("report-reply");
    type_in(&mut runtime, "The one that sends");
    press(&mut runtime, "report-answer");
    let sent = actions(&runtime).iter().any(|action| {
        matches!(action, Action::Send { thread, message }
            if thread == READY && message.text == "The one that sends")
    });
    assert!(sent);
    assert!(said(&runtime).contains("An agent is writing the issue."));
}

#[test]
fn what_was_written_is_there_after_a_restart() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let mut runtime = scene("report-writing");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", false);
    settle(&mut runtime);
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .flush_unsent();
    drop(runtime);

    let mut runtime = scene("light");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", true);
    settle(&mut runtime);
    press(&mut runtime, "report-button");
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
    assert_eq!(main_of(&runtime).pictures_for(WRITING).len(), 1);
}

#[test]
fn escape_closes_it_and_keeps_the_words() {
    let mut runtime = scene("report-writing");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!there(&runtime, "report-box"));
    press(&mut runtime, "report-button");
    assert_eq!(main_of(&runtime).report_words().text, WORDS);
}

/// Beside a conversation's message field, and under whatever else is in that corner.
#[test]
fn the_button_covers_nothing() {
    let apart = |a: [f32; 4], b: [f32; 4]| {
        a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1]
    };
    for name in [
        "report-button",
        "report-terminal",
        "report-beside",
        "report-browser",
        "diff",
    ] {
        for size in [(1360.0, 860.0), (900.0, 640.0), (640.0, 480.0)] {
            let runtime = scene_in(name, size, || talia_native::scenes::NOW);
            let all = runtime.elements();
            let button = all.iter().find(|one| one.path.ends_with("report-button"));
            let button = button.unwrap_or_else(|| panic!("no button: {name}")).rect;
            assert!(button[0] + button[2] <= size.0 && button[1] + button[3] <= size.1);
            let talks = |panel: &str| {
                let mut within = all.iter().filter(|one| one.path.starts_with(panel));
                within.any(|one| one.path.ends_with("/composer"))
            };
            for one in &all {
                let taken = match one.path.rsplit('/').next() {
                    Some("composer" | "details-scroll") => true,
                    // A conversation has the button in the margin of its message field.
                    Some("panel") => !talks(&one.path),
                    _ => false,
                };
                assert!(
                    !taken || apart(button, one.rect),
                    "{name} {size:?} {}",
                    one.path
                );
            }
        }
    }
}
