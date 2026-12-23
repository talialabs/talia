//! "Publish repository": what is said before the press, one press one repository, and what a lost
//! answer says.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::client::Event;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::window::actions;
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| one.accessible_name.is_some_and(|name| name.contains(words)))
}

/// The requests of this method, with their numbers.
fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

const PUBLISH: &str = "sourceControl.publishRepository";

fn published() -> Value {
    json!({"repository": {"provider": "github", "nameWithOwner": "keeper/lighthouse",
            "url": "https://github.com/keeper/lighthouse", "sshUrl": ""},
        "remoteName": "origin", "remoteUrl": "", "branch": "main", "status": "pushed"})
}

#[test]
fn a_folder_without_a_remote_offers_publishing_from_both_buttons() {
    let mut runtime = scene("publish-menu");
    press(&mut runtime, "git-publish");
    assert!(runtime.find("publish-dialog").is_some());
    press(&mut runtime, "publish-cancel");
    assert!(runtime.find("publish-dialog").is_none());
    press(&mut runtime, "git-push-button");
    assert!(runtime.find("publish-dialog").is_some());
    // One with a remote has no such row.
    assert!(scene("git-menu").find("git-publish").is_none());
}

#[test]
fn the_place_is_said_before_the_press_and_one_press_publishes_once() {
    let mut runtime = scene("publish");
    assert!(says(
        &runtime,
        "Creates a private repository at github.com/keeper/lighthouse"
    ));
    assert!(sent(&runtime, PUBLISH).is_empty());
    press(&mut runtime, "publish-submit");
    runtime.click("publish-submit");
    settle(&mut runtime);
    let calls = sent(&runtime, PUBLISH);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"cwd": "/work/lighthouse", "provider": "github",
            "repository": "github.com/keeper/lighthouse", "visibility": "private",
            "remoteName": "origin", "protocol": "ssh"})
    );
    // Closed and opened again: it is still on its way, and cannot be sent twice.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_publish_dialog();
        main.open_publish_dialog();
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Publishing keeper/lighthouse"));
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").submit_publish();
    });
    assert_eq!(sent(&runtime, PUBLISH).len(), 1);
    answer(&mut runtime, calls[0].0, Ok(published()));
    assert!(says(&runtime, "Open on GitHub"));
}

#[test]
fn an_outcome_with_the_dialog_closed_is_told() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .close_publish_dialog();
    });
    answer(&mut runtime, number, Ok(published()));
    assert!(says(&runtime, "Repository published"));
}

#[test]
fn a_lost_answer_says_it_may_have_been_made() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection closed.".to_owned(),
    };
    answer(&mut runtime, number, Err(lost));
    assert!(says(
        &runtime,
        "No answer came; the repository keeper/lighthouse may have been created."
    ));
}

#[test]
fn a_refusal_is_said_in_the_dialog_and_can_be_tried_again() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    let refusal = Refusal {
        tag: "SourceControlRepositoryError".to_owned(),
        text: r#"{"detail":"A repository of that name exists."}"#.to_owned(),
    };
    answer(&mut runtime, number, Err(refusal));
    assert!(says(
        &runtime,
        "Publish failed: A repository of that name exists."
    ));
    press(&mut runtime, "publish-submit");
    assert_eq!(sent(&runtime, PUBLISH).len(), 2);
}
