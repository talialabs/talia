//! `/feedback` in a Codex thread: the request, the notice and what stays a message.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::feedback::Status;
use talia_native_client::connection::State as Connection;
use talia_native_client::forks::aside;
use talia_native_client::send::Picture;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::ways;
use crate::window::{actions, main_of};
use crate::{goes_on, later, scene, scene_timed, settle};

/// The number and payload of each upload that was asked for.
fn uploads(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let all = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "provider.uploadFeedback" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    all.collect()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.any(|text| text == words)
}

fn status(runtime: &Runtime<App>) -> Option<Status> {
    main_of(runtime)
        .feedback_notice()
        .map(|one| one.status.clone())
}

fn say(runtime: &mut Runtime<App>, words: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text(words);
    });
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(runtime);
}

#[test]
fn feedback_goes_to_the_server_and_not_to_the_agent() {
    let mut runtime = scene("feedback");
    say(&mut runtime, "/feedback it stopped halfway");
    let (number, payload) = uploads(&runtime).pop().expect("asked");
    assert_eq!(
        payload,
        json!({"threadId": "t1", "reason": "it stopped halfway"})
    );
    assert!(ways::sent(&runtime).is_empty());
    assert_eq!(main_of(&runtime).draft_words(), "");
    assert_eq!(status(&runtime), Some(Status::Uploading));

    // Nothing goes until it is there: the words stay.
    say(&mut runtime, "And another thing");
    assert!(ways::sent(&runtime).is_empty());
    assert_eq!(main_of(&runtime).draft_words(), "And another thing");

    ways::reply(&mut runtime, number, Ok(json!({"feedbackId": "fb-1"})));
    assert_eq!(status(&runtime), Some(Status::Sent("fb-1".to_owned())));
    runtime.update(|app, _| app.main_mut().expect("a screen").dismiss_feedback());
    assert_eq!(status(&runtime), None);
}

#[test]
fn feedback_that_fails_says_why() {
    let mut runtime = scene("feedback");
    say(&mut runtime, "/feedback");
    let (number, payload) = uploads(&runtime).pop().expect("asked");
    assert_eq!(payload, json!({"threadId": "t1"}));
    let why = Refusal {
        tag: String::new(),
        text: "The provider session is no longer running. Send a message first.".to_owned(),
    };
    ways::reply(&mut runtime, number, Err(why.clone()));
    assert_eq!(status(&runtime), Some(Status::Failed(why.text)));
}

/// Makes the account that the field shows one of `driver`'s.
fn account_of(runtime: &mut Runtime<App>, driver: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let (account, _) = main.usage_account().expect("an account");
        let mut config = main.server_config().value().clone();
        let providers = config["providers"].as_array_mut().expect("providers");
        let one = providers
            .iter_mut()
            .find(|one| one["instanceId"] == account.as_str());
        one.expect("the account")["driver"] = driver.into();
        main.set_config(&config);
    });
    settle(runtime);
}

#[test]
fn only_the_whole_message_is_the_command() {
    for words in [
        "Run /feedback please",
        "/feedbacks",
        "From the log:\n/feedback",
        "`/feedback`",
    ] {
        let mut runtime = scene("feedback");
        say(&mut runtime, words);
        assert!(uploads(&runtime).is_empty(), "{words:?}");
        let sent = ways::sent(&runtime).pop().expect("a message");
        assert_eq!(sent.1.text, words);
    }
}

#[test]
fn a_draft_that_is_only_there_is_not_uploaded() {
    let mut runtime = scene("feedback");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text("/feedback");
    });
    ways::open(&mut runtime, "t2");
    ways::open(&mut runtime, "t1");
    assert_eq!(main_of(&runtime).draft_words(), "/feedback");
    assert!(uploads(&runtime).is_empty());
}

#[test]
fn a_link_that_brings_the_command_does_not_send_it() {
    let mut runtime = scene("feedback");
    runtime.state.machines.current = Some("environment".to_owned());
    let link = "talia://threads/environment/t1?prompt=%2Ffeedback".to_owned();
    runtime.update(move |app, tx| app.open_link(link, tx).expect("taken"));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).draft_words(), "/feedback");
    assert!(uploads(&runtime).is_empty());
}

#[test]
fn an_agents_words_are_not_the_command() {
    let mut runtime = scene("feedback-said");
    settle(&mut runtime);
    assert!(uploads(&runtime).is_empty());
    assert!(main_of(&runtime).feedback_notice().is_none());
}

/// A message that was pressed for another program waits behind a picture. The account is one of
/// Codex by the time it goes: it is still the message that was pressed.
#[test]
fn a_held_message_is_not_uploaded_when_it_goes() {
    let mut runtime = scene("feedback");
    runtime.state.clipboard = || {
        let png = b"\x89PNG\r\n\x1a\n".to_vec();
        Some(Picture::new("pasted.png", png).expect("a picture"))
    };
    runtime.click("message");
    let mut paste = KeyEvent::from(Key::Text("v".into()));
    paste.mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::NONE
    };
    runtime.key(paste);
    settle(&mut runtime);
    say(&mut runtime, "One");
    let first = ways::sent(&runtime).pop().expect("sent");
    account_of(&mut runtime, "claudeAgent");
    say(&mut runtime, "/feedback");
    assert_eq!(
        ways::sent(&runtime).len(),
        1,
        "it waits for the one before it"
    );

    account_of(&mut runtime, "codex");
    runtime.update(|app, _| {
        app.main_mut().expect("a screen").heard(Event::Sent {
            thread: first.0.clone(),
            message: first.1.clone(),
            sequence: 7,
        });
    });
    settle(&mut runtime);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(uploads(&runtime).is_empty());
    assert_eq!(
        ways::sent(&runtime).pop().expect("sent").1.text,
        "/feedback"
    );
}

#[test]
fn a_queued_message_saved_as_the_command_is_not_uploaded() {
    let mut runtime = scene("queue-edit");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text("/feedback");
    });
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    assert!(uploads(&runtime).is_empty());
}

#[test]
fn a_press_that_was_on_its_way_does_not_upload_a_links_words() {
    let mut runtime = scene_timed("feedback", goes_on);
    runtime.state.machines.current = Some("environment".to_owned());
    let link = "talia://threads/environment/t1?prompt=%2Ffeedback".to_owned();
    runtime.update(move |app, tx| app.open_link(link, tx).expect("taken"));
    runtime.update(|_, _| ());
    runtime.click("send");
    assert!(uploads(&runtime).is_empty());
    later(1.0);
    settle(&mut runtime);
    // The same words go by a press that comes after they have stood there.
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    assert_eq!(uploads(&runtime).len(), 1);
}

/// Writes the command and presses the keys that send and go to a new thread.
fn send_and_new(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text("/feedback");
        main.draft.focused = true;
    });
    settle(runtime);
    let mut enter = KeyEvent::from(Key::Enter);
    enter.mods = Mods {
        cmd: true,
        alt: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::NONE
    };
    runtime.key(enter);
    settle(runtime);
}

#[test]
fn an_edited_queued_message_is_not_uploaded_by_a_shortcut() {
    // The keys do upload from a field that holds a message.
    let mut runtime = scene("feedback");
    send_and_new(&mut runtime);
    assert_eq!(uploads(&runtime).len(), 1);

    let config = main_of(&scene("feedback")).server_config().value().clone();
    let mut runtime = scene("queue-edit");
    runtime.update(move |app, _| {
        app.main_mut().expect("the main screen").set_config(&config);
    });
    settle(&mut runtime);
    send_and_new(&mut runtime);
    assert!(uploads(&runtime).is_empty());
    assert_eq!(main_of(&runtime).draft_words(), "/feedback");
}

#[test]
fn without_a_connection_the_words_stay() {
    let mut runtime = scene("feedback");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").view.connection = Connection::Waiting {
            reason: "The connection broke.".to_owned().into(),
            failures: 2,
        };
    });
    say(&mut runtime, "/feedback the lamp stays dark");
    assert!(uploads(&runtime).is_empty());
    assert_eq!(
        main_of(&runtime).draft_words(),
        "/feedback the lamp stays dark"
    );
    assert!(shows(&runtime, "Not connected: message not sent"));
}

#[test]
fn no_answer_is_not_told_as_a_failure() {
    let mut runtime = scene("feedback");
    say(&mut runtime, "/feedback");
    let (number, _) = uploads(&runtime).remove(0);
    ways::reply(
        &mut runtime,
        number,
        Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke.".to_owned(),
        }),
    );
    assert_eq!(status(&runtime), Some(Status::Unsure));
}

#[test]
fn with_a_thread_chip_it_is_a_message() {
    let mut runtime = scene("feedback");
    let chip = aside::link("The other thread", "t2");
    say(&mut runtime, &format!("/feedback see {chip}"));
    assert!(uploads(&runtime).is_empty());
    assert_eq!(ways::sent(&runtime).len(), 1);
}

#[test]
fn to_another_program_it_is_a_message() {
    let mut runtime = scene("cite");
    say(&mut runtime, "/feedback slow");
    assert!(uploads(&runtime).is_empty());
    assert_eq!(
        ways::sent(&runtime).pop().expect("sent").1.text,
        "/feedback slow"
    );
}
