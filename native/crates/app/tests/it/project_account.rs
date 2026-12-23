//! A project's page of defaults: its own GitHub login.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::trackers_scenes;
use talia_native_client::{Action, Refusal, trackers};

use crate::window::{actions, main_of, toasted};
use crate::{scene, settle};

const UPDATE: &str = "server.updateSettings";
const READ: &str = "server.getSettings";
const RULE: &str = "harbour/tide-tables";

fn patches(runtime: &Runtime<App>) -> Vec<Value> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == UPDATE => {
                Some(call.payload["patch"]["sourceControlHosts"]["github"]["hosts"].clone())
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

/// The settings as the server shows them with these choices for the hosts.
fn settings(runtime: &Runtime<App>, hosts: Value) -> Value {
    let mut settings = main_of(runtime).server_config().settings().clone();
    settings["sourceControlHosts"] = json!({"github": {"hosts": hosts}});
    settings
}

fn chosen(account: &str) -> Value {
    json!({"github.com": {"enabled": true, "repositories": {RULE: account}}})
}

#[test]
fn the_row_hides_the_logins_until_asked_and_saves_the_choice() {
    let mut runtime = scene("project-account");
    assert!(runtime.find("project-account-row").is_some());
    assert!(says(&runtime, RULE));
    assert!(!says(&runtime, "octo-keeper"));
    press(&mut runtime, "project-account-show");
    assert!(says(&runtime, "Default (octo-keeper)"));
    press(&mut runtime, "project-account-trigger");
    press(&mut runtime, "project-account-option-mira-works");
    assert_eq!(patches(&runtime), [chosen("mira-works")]);
    let now = settings(&runtime, chosen("mira-works"));
    answer(&mut runtime, UPDATE, Ok(now));
    assert!(says(&runtime, "mira-works"));
    // Back to what the owner says.
    press(&mut runtime, "project-account-trigger");
    press(&mut runtime, "project-account-option-active cli account");
    assert_eq!(patches(&runtime).pop(), Some(json!({})));
}

#[test]
fn a_login_that_is_gone_can_be_cleared_and_a_lost_answer_is_said() {
    let mut runtime = scene("project-account");
    let now = settings(&runtime, chosen("old-mira"));
    let mut config = main_of(&runtime).server_config().value().clone();
    config["settings"] = now;
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .set_config(&config);
    settle(&mut runtime);
    assert!(says(&runtime, "The chosen login is no longer signed in"));
    press(&mut runtime, "project-account-clear");
    assert_eq!(patches(&runtime), [json!({})]);
    answer(
        &mut runtime,
        UPDATE,
        Err(Refusal {
            tag: "NotReached".to_owned(),
            text: "The connection broke.".to_owned(),
        }),
    );
    assert_eq!(
        toasted(&runtime).expect("a message").0,
        "No answer from the server: the GitHub account choice may have been saved."
    );
}

#[test]
fn there_is_no_row_without_a_choice_to_make() {
    let mut runtime = scene("project-account");
    let mut found = trackers_scenes::found();
    found["sourceControlProviders"][0]["auth"]["accounts"] = json!([
        {"host": "github.com", "account": "octo-keeper", "active": true, "authenticated": true}
    ]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.scan_tools();
    settle(&mut runtime);
    answer(&mut runtime, trackers::DISCOVER, Ok(found));
    assert!(runtime.find("project-account-row").is_none());
    // Not on GitHub as far as the server knows: nothing is asked for and nothing shown.
    let runtime = scene("project-settings");
    assert!(runtime.find("project-account-row").is_none());
}

#[test]
fn a_session_that_may_not_write_the_settings_cannot_choose() {
    let mut runtime = scene("project-account");
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_write_project_account(false);
    main.choose_project_account("p1", Some("mira-works".to_owned()));
    settle(&mut runtime);
    assert!(says(&runtime, "may not change the server's settings"));
    assert!(patches(&runtime).is_empty());
}

#[test]
fn settings_that_were_not_read_again_are_said_and_can_be_asked_for() {
    let mut runtime = scene("project-account");
    press(&mut runtime, "project-account-show");
    press(&mut runtime, "project-account-trigger");
    press(&mut runtime, "project-account-option-mira-works");
    // The answer is lost, so the settings are asked for, and that is refused.
    answer(
        &mut runtime,
        UPDATE,
        Err(Refusal {
            tag: "NotReached".to_owned(),
            text: "The connection broke.".to_owned(),
        }),
    );
    answer(
        &mut runtime,
        READ,
        Err(Refusal {
            tag: "ServerSettingsError".to_owned(),
            text: "The file is locked.".to_owned(),
        }),
    );
    assert!(says(&runtime, "The settings could not be read."));
    press(&mut runtime, "project-account-read-again");
    assert!(!says(&runtime, "The settings could not be read."));
    let now = settings(&runtime, json!({}));
    answer(&mut runtime, READ, Ok(now));
    press(&mut runtime, "project-account-trigger");
    press(&mut runtime, "project-account-option-mira-works");
    assert_eq!(
        patches(&runtime),
        [chosen("mira-works"), chosen("mira-works")]
    );
}
