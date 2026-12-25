//! Settings → Source control → GitHub: the GitHub App's sign-in card.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::trackers_scenes;
use talia_native_client::{Action, Event, Refusal, app_sign_in, trackers};

use crate::window::{actions, main_of, toasted};
use crate::{scene, settle};

const UPDATE: &str = "server.updateSettings";
const CODE: &str = "Code WDJB-MJHT";

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn answer(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    trackers_scenes::answer(main, method, value);
    settle(runtime);
}

/// Answers one request, which need not be the newest.
fn answer_number(runtime: &mut Runtime<App>, number: u64, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: value,
    });
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_center(key.to_owned()));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|one| one.accessible_name)
        .any(|name| name.contains(words))
}

fn broke() -> Refusal {
    Refusal {
        tag: "NotReached".to_owned(),
        text: "The connection broke.".to_owned(),
    }
}

fn refused(detail: &str) -> Refusal {
    Refusal {
        tag: "SourceControlSignInError".to_owned(),
        text: json!({"_tag": "SourceControlSignInError", "detail": detail}).to_string(),
    }
}

/// The settings as the server shows them with these of GitHub.
fn settings(runtime: &Runtime<App>, github: Value) -> Value {
    let mut settings = main_of(runtime).server_config().settings().clone();
    settings["sourceControlHosts"] = json!({ "github": github });
    settings
}

/// A sign-in up to the code.
fn waiting() -> Runtime<App> {
    let mut runtime = scene("source-control-sign-in");
    press(&mut runtime, "app-sign-in");
    answer(
        &mut runtime,
        app_sign_in::START,
        Ok(trackers_scenes::prompt()),
    );
    runtime
}

#[test]
fn the_card_is_shown_only_where_the_server_has_an_app() {
    let runtime = scene("source-control-token");
    assert!(runtime.find("app-sign-in-card").is_none());
    assert!(!says(&runtime, "Or use your own credentials"));
    let runtime = scene("source-control-sign-in");
    assert!(runtime.find("app-sign-in-card").is_some());
    assert!(says(&runtime, "Sign in with GitHub"));
    assert!(says(&runtime, "Or use your own credentials"));
}

#[test]
fn a_code_is_shown_and_copied_and_the_wait_ends_signed_in() {
    let mut runtime = scene("source-control-sign-in");
    press(&mut runtime, "app-sign-in");
    let asked = json!({"provider": "github", "host": "github.com"});
    let started = calls(&runtime, app_sign_in::START);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].1, asked);
    assert!(runtime.find("app-starting").is_some());
    answer(
        &mut runtime,
        app_sign_in::START,
        Ok(trackers_scenes::prompt()),
    );
    assert_eq!(calls(&runtime, app_sign_in::WAIT).len(), 1);
    assert_eq!(calls(&runtime, app_sign_in::WAIT)[0].1, asked);
    assert!(says(&runtime, CODE));
    assert!(says(&runtime, "Waiting for approval · code expires at "));
    press(&mut runtime, "app-copy");
    assert!(says(&runtime, "Copied"));

    let looked = calls(&runtime, trackers::DISCOVER).len();
    answer(
        &mut runtime,
        app_sign_in::WAIT,
        Ok(json!({"account": "octo-keeper"})),
    );
    assert_eq!(calls(&runtime, trackers::DISCOVER).len(), looked + 1);
    let now = settings(&runtime, json!({"signIns": {"github.com": "••••••"}}));
    answer(&mut runtime, "server.getSettings", Ok(now));
    assert!(says(&runtime, "Sign out"));
    assert!(!says(&runtime, CODE));
    assert!(says(&runtime, "••••••"));
    press(&mut runtime, "app-show-account");
    assert!(says(&runtime, "Hide account"));
    assert!(says(&runtime, "Install on an organization"));
    assert!(says(&runtime, "Manage on GitHub"));
}

#[test]
fn a_late_answer_of_an_older_attempt_changes_nothing() {
    let mut runtime = waiting();
    let old = calls(&runtime, app_sign_in::WAIT)[0].0;
    press(&mut runtime, "app-cancel");
    assert_eq!(calls(&runtime, app_sign_in::CANCEL).len(), 1);
    assert!(!says(&runtime, CODE));
    press(&mut runtime, "app-sign-in");
    answer(
        &mut runtime,
        app_sign_in::START,
        Ok(trackers_scenes::prompt()),
    );
    answer_number(
        &mut runtime,
        old,
        Err(refused("The sign-in was cancelled.")),
    );
    assert!(says(&runtime, CODE));
    assert!(!says(&runtime, "The sign-in was cancelled."));

    // A cancel while the code is still being fetched: it is not shown when it comes.
    press(&mut runtime, "app-cancel");
    press(&mut runtime, "app-sign-in");
    let start = calls(&runtime, app_sign_in::START)
        .pop()
        .expect("a start")
        .0;
    let waits = calls(&runtime, app_sign_in::WAIT).len();
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .cancel_app_sign_in();
    answer_number(&mut runtime, start, Ok(trackers_scenes::prompt()));
    assert!(!says(&runtime, CODE));
    assert_eq!(calls(&runtime, app_sign_in::WAIT).len(), waits);
}

#[test]
fn a_failure_is_said_in_the_servers_words_and_can_be_tried_again() {
    let mut runtime = scene("source-control-sign-in-failed");
    assert!(says(&runtime, "The sign-in code expired. Start again."));
    assert!(says(&runtime, "Try again"));
    press(&mut runtime, "app-sign-in");
    assert!(!says(&runtime, "The sign-in code expired."));
    answer(
        &mut runtime,
        app_sign_in::START,
        Err(refused("The server could not reach GitHub.")),
    );
    assert!(says(&runtime, "The server could not reach GitHub."));
}

#[test]
fn a_connection_lost_while_waiting_is_said() {
    let mut runtime = scene("source-control-sign-in");
    press(&mut runtime, "app-sign-in");
    answer(&mut runtime, app_sign_in::START, Err(broke()));
    assert!(says(&runtime, "No answer from the server. Start again."));
    // The wait only listens: the client asks it again on the next connection.
    assert!(app_sign_in::wait().asks_again());
    assert!(!app_sign_in::start().asks_again());
    let mut runtime = waiting();
    answer(&mut runtime, app_sign_in::WAIT, Err(broke()));
    assert!(says(&runtime, "No answer from the server. Start again."));
}

#[test]
fn leaving_the_page_puts_the_card_back_and_a_saved_session_is_still_read() {
    let mut runtime = waiting();
    press(&mut runtime, "settings-back");
    press(&mut runtime, "nav-source-control");
    answer(
        &mut runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::with_app()),
    );
    answer(
        &mut runtime,
        trackers::LIST,
        Ok(trackers_scenes::accounts()),
    );
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .may_write_trackers(Some(true));
    settle(&mut runtime);
    press(&mut runtime, "host:github");
    assert!(!says(&runtime, CODE));
    assert!(says(&runtime, "Sign in with GitHub"));
    let read = calls(&runtime, "server.getSettings").len();
    answer(
        &mut runtime,
        app_sign_in::WAIT,
        Ok(json!({"account": "octo-keeper"})),
    );
    assert_eq!(calls(&runtime, "server.getSettings").len(), read + 1);
}

#[test]
fn signing_out_sends_the_map_back_and_a_lost_answer_says_so() {
    let mut runtime = scene("source-control-signed-in");
    press(&mut runtime, "app-sign-out");
    let patch = calls(&runtime, UPDATE).pop().expect("a change").1["patch"].clone();
    assert_eq!(
        patch["sourceControlHosts"]["github"]["signIns"],
        json!({"github.com": ""})
    );
    answer(&mut runtime, UPDATE, Err(broke()));
    assert_eq!(
        toasted(&runtime).expect("a message").0,
        "No answer from the server: you may have been signed out."
    );
    press(&mut runtime, "app-sign-out");
    let now = settings(&runtime, json!({"signIns": {"github.com": ""}}));
    answer(&mut runtime, UPDATE, Ok(now));
    assert!(says(&runtime, "Sign in with GitHub"));
}

#[test]
fn a_saved_token_is_said_to_go_before_the_sign_in() {
    let mut runtime = scene("source-control-signed-in");
    let github = json!({"signIns": {"github.com": "••••••"}, "tokens": {"github.com": "••••••"}});
    let mut config = main_of(&runtime).server_config().value().clone();
    config["settings"] = settings(&runtime, github);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    settle(&mut runtime);
    assert!(says(
        &runtime,
        "the token saved below is used while it can be read"
    ));
    assert!(runtime.find("app-show-account").is_none());
}

#[test]
fn a_session_that_may_not_write_the_settings_cannot_sign_in() {
    let mut runtime = scene("source-control-sign-in");
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_write_trackers(Some(false));
    main.start_app_sign_in();
    main.app_sign_out();
    settle(&mut runtime);
    press(&mut runtime, "app-sign-in");
    assert!(calls(&runtime, app_sign_in::START).is_empty());
    assert!(calls(&runtime, UPDATE).is_empty());
}
