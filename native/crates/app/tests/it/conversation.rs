//! What is done with a thread's messages and runs.

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::app::conversation::{Loaded, Opened};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

#[test]
fn a_failed_run_is_sent_again_once_and_its_strip_can_be_put_away() {
    let mut runtime = scene("run-failed");
    let sent = actions(&runtime).len();
    click(&mut runtime, "retry");
    // Under way: a second press does nothing, also later than a double one.
    runtime.frame(1.0);
    click(&mut runtime, "retry");
    let asked = &actions(&runtime)[sent..];
    let [Action::Call { call, .. }] = asked else {
        panic!("{asked:?}");
    };
    assert_eq!(call.payload["type"], "message.dispatch");
    assert_eq!(call.payload["retryOfRunId"], "r1");
    assert_eq!(call.payload["text"], "Import last year's tide log.");

    // Taken, but the server has not said yet how the run goes on: still no second press.
    let &Action::Call { number, .. } = &asked[0] else {
        unreachable!();
    };
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Ok(json!({}));
    main.heard(Event::Answered { number, answer });
    settle(&mut runtime);
    runtime.frame(1.0);
    click(&mut runtime, "retry");
    assert_eq!(actions(&runtime).len(), sent + 1);

    assert!(runtime.find("failed-run").is_some());
    click(&mut runtime, "dismiss");
    assert!(runtime.find("failed-run").is_none());
}

#[test]
fn a_sent_picture_opens_over_the_window_and_closes_again() {
    let mut runtime = scene("sent-pictures");
    // Each picture that is not here is asked for once.
    let asked = { actions(&runtime).iter() }
        // A project's own icon is asked for with the same method.
        .filter(|action| matches!(action, Action::Call { call, .. }
            if call.method == "assets.createUrl" && call.payload["resource"]["attachmentId"].is_string()))
        .count();
    assert_eq!(asked, 4);

    // Its close button: a file's card has a part named "preview" too.
    assert!(runtime.find("close-preview").is_none());
    click(&mut runtime, "picture:chart");
    assert!(runtime.find("close-preview").is_some());
    click(&mut runtime, "close-preview");
    assert!(runtime.find("close-preview").is_none());
}

#[test]
fn a_picture_that_could_not_be_reached_is_asked_for_again_and_a_refused_one_is_not() {
    let mut runtime = scene("sent-pictures");
    for (id, tag) in [("chart", NOT_REACHED), ("north", "")] {
        let asked = { actions(&runtime).iter() }.find_map(|action| match action {
            Action::Call { number, call } if call.payload["resource"]["attachmentId"] == id => {
                Some(*number)
            }
            _ => None,
        });
        let number = asked.expect("asked for");
        let main = runtime.state.main_mut().expect("the main screen");
        let answer = Err(Refusal {
            tag: tag.to_owned(),
            text: "no".to_owned(),
        });
        main.heard(Event::Answered { number, answer });
    }
    let pictures = main_of(&runtime).sent_pictures();
    assert!(!pictures.contains_key("chart"));
    assert!(matches!(pictures.get("north"), Some(Loaded::Gone)));
}

#[test]
fn a_link_to_a_file_opens_it_in_the_panel_and_a_page_does_not() {
    let mut runtime = scene("file-open");
    assert!(runtime.find("file-head").is_some());
    let main = main_of(&runtime);
    assert!(matches!(
        main.opened_file("src/signal.rs"),
        Some(Opened::Ready { .. })
    ));
    assert_eq!(main.opened_line("src/signal.rs"), Some(3));
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(!main.open_link("https://example.com/a.rs"));
    main.close_surface("file:src/signal.rs");
    assert!(main.opened_file("src/signal.rs").is_none());
}

#[test]
fn a_run_is_sent_again_only_once_the_thread_has_the_access_that_was_chosen() {
    let lost = || Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    };
    for (to_access, to_message, notice) in [
        (Err(lost()), None, "Not sent. The connection broke."),
        (
            Ok(json!({})),
            Some(Err(lost())),
            "It is not known whether the message was sent. The connection broke. Look at the \
             thread before you send it again.",
        ),
    ] {
        let mut runtime = scene("run-failed");
        let main = runtime.state.main_mut().expect("the main screen");
        main.choose_access("approval-required");
        settle(&mut runtime);
        let sent = actions(&runtime).len();
        click(&mut runtime, "retry");
        let answer_last = |runtime: &mut Runtime<App>, answer: Result<_, Refusal>| {
            let Some(&Action::Call { number, .. }) = actions(runtime).last() else {
                panic!("a call");
            };
            let main = runtime.state.main_mut().expect("the main screen");
            main.heard(Event::Answered { number, answer });
            settle(runtime);
        };
        let kinds = |runtime: &Runtime<App>| {
            let all = actions(runtime)[sent..].iter().map(|action| match action {
                Action::Call { call, .. } => call.payload["type"].as_str().map(str::to_owned),
                _ => None,
            });
            all.collect::<Vec<_>>()
        };
        let access = Some("thread.runtime-mode.set".to_owned());
        assert_eq!(kinds(&runtime), std::slice::from_ref(&access));
        answer_last(&mut runtime, to_access);
        if let Some(to_message) = to_message {
            let message = Some("message.dispatch".to_owned());
            assert_eq!(kinds(&runtime), [access, message]);
            answer_last(&mut runtime, to_message);
        } else {
            assert_eq!(kinds(&runtime).len(), 1);
        }
        assert_eq!(main_of(&runtime).notice.as_deref(), Some(notice));
    }
}
