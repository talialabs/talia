//! A Codex that the server installs and runs for a ChatGPT account.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::codex_setup_scenes::{config, state};
use talia_native::sign_in_scenes::chatgpt_state;
use talia_native_client::{Action, Event, News, Refusal};

use crate::providers::press;
use crate::window::{actions, main_of};
use crate::{scene, settle};

const START: &str = "provider.install.start";
const CANCEL: &str = "provider.install.cancel";
const SIGN_IN: &str = "provider.auth.start";
const SAVE: &str = "server.updateSettings";

/// The calls of `method`, oldest first, with their numbers.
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

fn asked(runtime: &Runtime<App>, method: &str) -> (u64, Value) {
    calls(runtime, method)
        .pop()
        .unwrap_or_else(|| panic!("{method} was not asked"))
}

/// Every stream of `method` for `instance`.
fn followers(runtime: &Runtime<App>, method: &str, instance: &str) -> Vec<u64> {
    let of = json!({"instanceId": instance});
    let numbers = actions(runtime).iter().filter_map(|action| match action {
        Action::Follow { number, follow } if follow.method == method && follow.payload == of => {
            Some(*number)
        }
        _ => None,
    });
    numbers.collect()
}

/// The stream of `method` for `instance` that was followed last.
fn followed(runtime: &Runtime<App>, method: &str, instance: &str) -> u64 {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow }
                if follow.method == method && follow.payload == json!({"instanceId": instance}) =>
            {
                Some(*number)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("nobody follows {method} of {instance}"))
}

fn heard(runtime: &mut Runtime<App>, event: Event) {
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .heard(event);
    settle(runtime);
}

fn told(runtime: &mut Runtime<App>, number: u64, state: Value) {
    let news = News::Values(vec![state]);
    heard(runtime, Event::Streamed { number, news });
}

fn answered(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    heard(runtime, Event::Answered { number, answer });
}

fn set_config(runtime: &mut Runtime<App>, config: &Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(config);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    format!("{:?}", runtime.elements()).contains(words)
}

/// The provider's page of a Codex with nothing installed, and the numbers of its two streams.
fn page() -> (Runtime<App>, u64, u64) {
    let mut runtime = scene("codex-install");
    let install = followed(&runtime, "provider.install.subscribe", "codex");
    let auth = followed(&runtime, "provider.auth.subscribe", "codex");
    told(&mut runtime, install, state("idle", None));
    (runtime, install, auth)
}

#[test]
fn codex_is_installed_and_then_signed_in() {
    let (mut runtime, install, _) = page();
    // The fields of the Codex that is there are not those of one the server installs.
    assert!(runtime.find("provider-config-binaryPath").is_none());
    assert!(runtime.find("codex-binary-path").is_some());
    assert!(says(&runtime, "Selected by talia."));

    press(&mut runtime, "account-sign-in");
    let (number, payload) = asked(&runtime, START);
    assert_eq!(payload, json!({"instanceId": "codex"}));
    assert!(calls(&runtime, SIGN_IN).is_empty());
    answered(&mut runtime, number, Ok(state("downloading", None)));
    assert!(says(&runtime, "Downloading 42.0 of 98.0 MB."));
    assert!(runtime.find("codex-install-cancel").is_some());
    assert!(runtime.find("account-sign-in").is_none());

    let mut verifying = state("verifying", None);
    verifying["operationId"] = "install-1".into();
    told(&mut runtime, install, verifying);
    assert!(says(&runtime, "Checking Codex."));
    assert!(calls(&runtime, SIGN_IN).is_empty());

    let mut done = state("succeeded", Some("0.151.0"));
    done["operationId"] = "install-1".into();
    told(&mut runtime, install, done);
    let (_, payload) = asked(&runtime, SIGN_IN);
    assert_eq!(payload["instanceId"], "codex");
    assert_eq!(payload["methodId"], "chatgpt");
    assert_eq!(calls(&runtime, SIGN_IN).len(), 1);
}

#[test]
fn a_cancelled_install_signs_nobody_in() {
    let (mut runtime, install, _) = page();
    press(&mut runtime, "account-sign-in");
    let (number, _) = asked(&runtime, START);
    answered(&mut runtime, number, Ok(state("downloading", None)));

    press(&mut runtime, "codex-install-cancel");
    let (number, payload) = asked(&runtime, CANCEL);
    assert_eq!(
        payload,
        json!({"instanceId": "codex", "operationId": "install-1"})
    );
    let mut cancelled = state("cancelled", None);
    cancelled["operationId"] = "install-1".into();
    told(&mut runtime, install, cancelled.clone());
    answered(&mut runtime, number, Ok(cancelled));
    assert!(calls(&runtime, SIGN_IN).is_empty());
    assert!(runtime.find("account-sign-in").is_some());
    assert!(runtime.find("codex-setup-problem").is_none());
}

#[test]
fn a_failed_install_and_a_refused_start_are_told() {
    let (mut runtime, install, _) = page();
    press(&mut runtime, "account-sign-in");
    let (number, _) = asked(&runtime, START);
    let refusal = Refusal {
        tag: "ProviderSetupError".to_owned(),
        text: json!({"detail": "The disk is full."}).to_string(),
    };
    answered(&mut runtime, number, Err(refusal));
    assert!(runtime.find("codex-setup-problem").is_some());
    assert!(says(&runtime, "The disk is full."));

    press(&mut runtime, "account-sign-in");
    let (number, _) = asked(&runtime, START);
    answered(&mut runtime, number, Ok(state("downloading", None)));
    assert!(runtime.find("codex-setup-problem").is_none());
    let mut failed = state("failed", None);
    failed["operationId"] = "install-1".into();
    failed["message"] = "The download did not match.".into();
    told(&mut runtime, install, failed);
    assert!(says(&runtime, "The download did not match."));
    assert!(calls(&runtime, SIGN_IN).is_empty());
}

#[test]
fn a_state_that_cannot_be_read_is_told() {
    let (mut runtime, install, _) = page();
    let ended = Some(Refusal {
        tag: "ProviderSetupError".to_owned(),
        text: "no".to_owned(),
    });
    heard(
        &mut runtime,
        Event::Streamed {
            number: install,
            news: News::Ended(ended),
        },
    );
    assert!(says(&runtime, "Could not read Codex setup status."));
}

#[test]
fn an_update_installs_and_does_not_sign_in() {
    let mut runtime = scene("codex-managed");
    press(&mut runtime, "codex-update");
    let (number, payload) = asked(&runtime, START);
    assert_eq!(payload, json!({"instanceId": "codex"}));
    answered(
        &mut runtime,
        number,
        Ok(state("succeeded", Some("0.151.0"))),
    );
    assert!(runtime.find("codex-update").is_none());
    assert!(calls(&runtime, SIGN_IN).is_empty());
}

#[test]
fn the_existing_cli_can_be_taken_instead() {
    let (mut runtime, _, _) = page();
    press(&mut runtime, "codex-use-existing");
    let (_, payload) = asked(&runtime, SAVE);
    let mutation = &payload["providerInstanceMutation"];
    assert_eq!(mutation["operation"], "upsert");
    assert_eq!(mutation["instanceId"], "codex");
    assert_eq!(mutation["instance"]["config"]["setupMode"], "existing");
    assert!(!main_of(&runtime).codex_is_managed("codex"));
    assert!(runtime.find("codex-binary-path").is_none());
    assert!(runtime.find("provider-config-binaryPath").is_some());
}

#[test]
fn a_chatgpt_account_is_added_from_the_wizard() {
    let mut runtime = scene("codex-managed");
    press(&mut runtime, "settings-back");
    press(&mut runtime, "add-provider");
    press(&mut runtime, "add-chatgpt-account");
    assert!(runtime.find("add-provider-dialog").is_none());
    press(&mut runtime, "codex-account-add");
    let (number, payload) = asked(&runtime, SAVE);
    let mutation = &payload["providerInstanceMutation"];
    assert_eq!(mutation["operation"], "create");
    let id = mutation["instanceId"].as_str().expect("an id").to_owned();
    assert!(id.starts_with("codex_"));
    let entry = mutation["instance"].clone();
    assert_eq!(entry["displayName"], "ChatGPT - Personal");
    assert_eq!(entry["config"]["setupMode"], "managed");

    let mut after = config(true);
    after["settings"]["providerInstances"][&id] = entry;
    answered(&mut runtime, number, Ok(after["settings"].clone()));
    let mut snapshot = after["providers"][1].clone();
    snapshot["instanceId"] = id.as_str().into();
    snapshot["auth"] = json!({"status": "unauthenticated"});
    after["providers"]
        .as_array_mut()
        .expect("providers")
        .push(snapshot);
    set_config(&mut runtime, &after);
    let install = followed(&runtime, "provider.install.subscribe", &id);
    let auth = followed(&runtime, "provider.auth.subscribe", &id);
    assert!(calls(&runtime, SIGN_IN).is_empty());
    told(&mut runtime, install, state("idle", Some("0.151.0")));
    // The page of the programs follows it too, for itself.
    for number in followers(&runtime, "provider.install.subscribe", &id) {
        told(&mut runtime, number, state("idle", Some("0.151.0")));
    }
    let mut ways = chatgpt_state("idle");
    ways["instanceId"] = id.as_str().into();
    ways["methods"] = json!([{"id": "chatgpt", "name": "Sign in with ChatGPT"}]);
    told(&mut runtime, auth, ways);
    // It is installed: the sign-in starts by itself.
    let (_, payload) = asked(&runtime, SIGN_IN);
    assert_eq!(payload["instanceId"], id.as_str());
    assert!(runtime.find("sign-in").is_some());

    let last = after["providers"].as_array().expect("providers").len() - 1;
    after["providers"][last]["auth"] =
        json!({"status": "authenticated", "subscriptionSharing": true});
    set_config(&mut runtime, &after);
    assert!(main_of(&runtime).codex_account().is_none());
}

#[test]
fn adding_an_account_can_be_cancelled_and_says_why_it_failed() {
    let mut runtime = scene("codex-account");
    press(&mut runtime, "codex-account-add");
    let (number, _) = asked(&runtime, SAVE);
    let refusal = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: "The settings could not be written.".to_owned(),
    };
    answered(&mut runtime, number, Err(refusal));
    assert!(says(&runtime, "The settings could not be written."));
    press(&mut runtime, "codex-account-cancel");
    assert!(main_of(&runtime).codex_account().is_none());
    assert!(runtime.find("codex-account-add").is_none());
    assert_eq!(calls(&runtime, SAVE).len(), 1);
}
