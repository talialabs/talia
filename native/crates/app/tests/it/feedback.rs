//! `/feedback` in a Codex thread: the request, the notice and what stays a message.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::feedback::Status;
use talia_native_client::{Action, Refusal};

use crate::ways;
use crate::window::{actions, main_of};
use crate::{scene, settle};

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
