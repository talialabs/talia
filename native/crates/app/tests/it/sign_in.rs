//! Signing a provider in again.

use std::os::unix::fs::PermissionsExt as _;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::sign_in_scenes::{chatgpt_config, chatgpt_state, config, state, waiting};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, News, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::threads::say_to;
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// A code as claude.ai would show one, invented.
const CODE: &str = "invented-code#for-a-test";

const LINK: &str = "https://claude.ai/oauth/authorize?invented=1";

pub(crate) fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// The last call of `method`, with its number.
pub(crate) fn asked(runtime: &Runtime<App>, method: &str) -> (u64, Value) {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{method} was not asked"))
}

/// The number of the stream of `instance`'s sign-in that is followed now.
pub(crate) fn followed(runtime: &Runtime<App>, instance: &str) -> u64 {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Follow { number, follow }
                if follow.method == "provider.auth.subscribe"
                    && follow.payload == json!({"instanceId": instance}) =>
            {
                Some(*number)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("nobody follows {instance}"))
}

fn unfollowed(runtime: &Runtime<App>, wanted: u64) -> bool {
    actions(runtime)
        .iter()
        .any(|action| matches!(action, Action::Unfollow { number } if *number == wanted))
}

pub(crate) fn heard(runtime: &mut Runtime<App>, event: Event) {
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .heard(event);
    settle(runtime);
}

pub(crate) fn told(runtime: &mut Runtime<App>, number: u64, state: Value) {
    let news = News::Values(vec![state]);
    heard(runtime, Event::Streamed { number, news });
}

pub(crate) fn answered(runtime: &mut Runtime<App>, number: u64, answer: Value) {
    let answer = Ok(answer);
    heard(runtime, Event::Answered { number, answer });
}

fn configured(runtime: &mut Runtime<App>, signed_in: bool) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config(signed_in));
    settle(runtime);
}

/// Everything the window says, to look for what it must not say.
pub(crate) fn all_said(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

#[test]
fn the_notice_leads_to_a_sign_in_that_takes_the_code() {
    let mut runtime = scene("signed-out");
    assert!(runtime.find("signed-out").is_some());
    crate::stands(&mut runtime);
    click(&mut runtime, "signed-out-set-up");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, state("idle"));

    // Three ways to sign in stand beside the button, which starts with what they say.
    assert!(runtime.find("sign-in-method-trigger").is_some());
    click(&mut runtime, "account-sign-in");
    let (number, payload) = asked(&runtime, "provider.auth.start");
    assert_eq!(
        payload,
        json!({"instanceId": "claudeAgent", "callbackMode": "client"})
    );
    told(&mut runtime, stream, waiting());
    answered(&mut runtime, number, waiting());

    click(&mut runtime, "sign-in-open");
    assert_eq!(runtime.take_url_requests(), [LINK]);
    runtime.click("sign-in-code");
    enter(&mut runtime, CODE);
    settle(&mut runtime);
    let (number, payload) = asked(&runtime, "provider.auth.complete");
    assert_eq!(
        payload,
        json!({"instanceId": "claudeAgent", "flowId": "flow-1", "callbackUrl": CODE})
    );
    // Masked while it was typed: the window never said it, nor the link.
    let said = all_said(&runtime);
    assert!(!said.contains(CODE) && !said.contains("authorize?invented"));
    // Nor does printing what was sent.
    assert!(!format!("{:?}", actions(&runtime)).contains(CODE));

    let mut verifying = state("verifying");
    verifying["flowId"] = "flow-1".into();
    told(&mut runtime, stream, verifying.clone());
    answered(&mut runtime, number, verifying);
    assert!(main_of(&runtime).sign_in_code().text.is_empty());
    assert!(runtime.find("sign-in-working").is_some());

    told(&mut runtime, stream, state("succeeded"));
    configured(&mut runtime, true);
    assert!(runtime.find("signed-out").is_none());
    click(&mut runtime, "sign-in-done");
    assert!(runtime.find("sign-in").is_none());
    assert!(!unfollowed(&runtime, stream), "the page still shows Claude");
    click(&mut runtime, "close-settings");
    assert!(unfollowed(&runtime, stream));
}

#[test]
fn a_sign_in_that_fails_says_why_and_can_be_tried_again() {
    let mut runtime = scene("account");
    configured(&mut runtime, false);
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, state("idle"));
    click(&mut runtime, "account-sign-in");
    let (number, _) = asked(&runtime, "provider.auth.start");
    let refusal = talia_native_client::Refusal {
        tag: "ProviderSetupError".to_owned(),
        text: "Could not start Claude Code sign-in.".to_owned(),
    };
    let answer = Err(refusal);
    heard(&mut runtime, Event::Answered { number, answer });
    assert!(all_said(&runtime).contains("Could not start Claude Code sign-in."));

    let mut failed = state("failed");
    failed["message"] = "Claude Code could not finish sign-in. Start sign-in again.".into();
    told(&mut runtime, stream, failed);
    click(&mut runtime, "sign-in-start");
    let (_, payload) = asked(&runtime, "provider.auth.start");
    assert_eq!(payload["instanceId"], "claudeAgent");
}

#[test]
fn an_attempt_is_cancelled_and_the_dialog_closes() {
    let mut runtime = scene("sign-in");
    click(&mut runtime, "sign-in-cancel");
    let (number, payload) = asked(&runtime, "provider.auth.cancel");
    assert_eq!(
        payload,
        json!({"instanceId": "claudeAgent", "flowId": "flow-1"})
    );
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, state("cancelled"));
    answered(&mut runtime, number, state("cancelled"));
    assert!(runtime.find("sign-in").is_none());
    assert!(runtime.find("account-sign-in").is_some());
}

#[test]
fn a_late_answer_to_a_cancel_leaves_the_next_sign_in_open() {
    let mut runtime = scene("sign-in");
    click(&mut runtime, "sign-in-cancel");
    let (number, _) = asked(&runtime, "provider.auth.cancel");
    // The dialog is closed before the answer comes, and another agent's is opened.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    let mut other = config["providers"][0].clone();
    other["instanceId"] = "next".into();
    let providers = config["providers"].as_array_mut().expect("providers");
    providers.push(other);
    main.close_sign_in();
    main.set_config(&config);
    main.open_sign_in("next", true);
    settle(&mut runtime);
    answered(&mut runtime, number, state("cancelled"));
    let dialog = main_of(&runtime).sign_in_dialog();
    assert!(dialog.is_some_and(|one| one.instance == "next"));
}

#[test]
fn a_closed_dialog_is_taken_up_again_and_forgets_what_was_typed() {
    let mut runtime = scene("sign-in");
    runtime.click("sign-in-code");
    for letter in "half".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    click(&mut runtime, "sign-in-close");
    assert!(runtime.find("sign-in").is_none());
    assert!(main_of(&runtime).sign_in_code().text.is_empty());
    click(&mut runtime, "account-continue");
    assert!(runtime.find("sign-in-code").is_some());
}

#[test]
fn signing_out_asks_first() {
    let mut runtime = scene("account");
    click(&mut runtime, "account-sign-out");
    click(&mut runtime, "sign-out-no");
    assert!(!actions(&runtime).iter().any(
        |one| matches!(one, Action::Call { call, .. } if call.method == "provider.auth.logout")
    ));
    click(&mut runtime, "account-sign-out");
    say_to(&mut runtime, "sign-out-yes");
    let (_, payload) = asked(&runtime, "provider.auth.logout");
    assert_eq!(payload, json!({"instanceId": "claudeAgent"}));
}

#[test]
fn the_account_that_is_in_use_is_said_and_its_address_hidden_until_pressed() {
    for (scene_name, end) in [("account", ""), ("account-chatgpt", ".")] {
        let mut runtime = scene(scene_name);
        let said = all_said(&runtime);
        assert!(
            said.contains(&format!("Signed in as ••••••{end}")),
            "{scene_name}"
        );
        assert!(!said.contains("keeper@example.com"), "{scene_name}");
        click(&mut runtime, "account-email");
        assert!(all_said(&runtime).contains("Signed in as keeper@example.com"));
    }
}

#[test]
fn another_saved_account_is_connected_from_the_list() {
    let mut runtime = scene("account-chatgpt");
    click(&mut runtime, "account-change");
    // It stands on the account in use, which was used and so is not to be forgotten.
    assert!(runtime.find("account-remove-chatgpt-profile:one").is_none());
    click(&mut runtime, "pick-chatgpt-change-account");
    click(&mut runtime, "account-connect-chatgpt-change-account");
    let (_, payload) = asked(&runtime, "provider.auth.start");
    assert_eq!(
        payload,
        json!({"instanceId": "codex", "callbackMode": "client",
            "methodId": "chatgpt-change-account"})
    );
    assert!(runtime.find("account-picker").is_none());
    assert!(runtime.find("sign-in").is_some());
}

#[test]
fn a_connection_that_was_never_used_is_removed() {
    let mut runtime = scene("accounts");
    click(&mut runtime, "pick-chatgpt-profile:two");
    click(&mut runtime, "account-remove-chatgpt-profile:two");
    let (number, payload) = asked(&runtime, "provider.auth.removeMethod");
    assert_eq!(
        payload,
        json!({"instanceId": "codex", "methodId": "chatgpt-profile:two"})
    );
    let mut left = chatgpt_state("idle");
    left["methods"].as_array_mut().expect("the ways").pop();
    let stream = followed(&runtime, "codex");
    told(&mut runtime, stream, left.clone());
    answered(&mut runtime, number, left);
    assert!(runtime.find("pick-chatgpt-profile:two").is_none());
    assert!(runtime.find("account-picker").is_some());
}

#[test]
fn a_second_press_after_a_removal_removes_nothing_more() {
    let mut runtime = scene("accounts");
    let stream = followed(&runtime, "codex");
    let mut two = chatgpt_state("idle");
    let ways = two["methods"].as_array_mut().expect("the ways");
    ways.push(
        json!({"id": "chatgpt-profile:three", "name": "ChatGPT account · Buoy",
        "canRemove": true}),
    );
    told(&mut runtime, stream, two.clone());
    click(&mut runtime, "pick-chatgpt-profile:two");
    click(&mut runtime, "account-remove-chatgpt-profile:two");
    let (number, _) = asked(&runtime, "provider.auth.removeMethod");
    two["methods"]
        .as_array_mut()
        .expect("the ways")
        .retain(|way| way["id"] != "chatgpt-profile:two");
    told(&mut runtime, stream, two.clone());
    answered(&mut runtime, number, two);

    // No button for the other one came to stand there, and a press that was drawn for the
    // removed one does nothing.
    assert!(
        runtime
            .find("account-remove-chatgpt-profile:three")
            .is_none()
    );
    let main = runtime.state.main_mut().expect("the main screen");
    main.remove_account("chatgpt-profile:two");
    main.connect_account("chatgpt-profile:two");
    settle(&mut runtime);
    let removals = actions(&runtime).iter().filter(
        |one| matches!(one, Action::Call { call, .. } if call.method == "provider.auth.removeMethod"),
    );
    assert_eq!(removals.count(), 1);
    assert!(runtime.find("account-picker").is_some());
}

#[test]
fn with_nobody_signed_in_a_saved_account_or_another_is_offered() {
    let mut runtime = scene("account-chatgpt-out");
    click(&mut runtime, "account-other");
    let (_, payload) = asked(&runtime, "provider.auth.start");
    assert_eq!(payload["methodId"], "chatgpt-change-account");

    // With none saved there is one button.
    let mut runtime = scene("account-chatgpt-out");
    let stream = followed(&runtime, "codex");
    let mut none = chatgpt_state("idle");
    none["methods"]
        .as_array_mut()
        .expect("the ways")
        .truncate(2);
    told(&mut runtime, stream, none);
    assert!(runtime.find("account-reconnect").is_none());
    click(&mut runtime, "account-sign-in");
    let (_, payload) = asked(&runtime, "provider.auth.start");
    assert_eq!(payload["methodId"], "chatgpt");
}

#[test]
fn disconnecting_an_account_asks_first() {
    let mut runtime = scene("account-chatgpt");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&chatgpt_config(true));
    settle(&mut runtime);
    click(&mut runtime, "account-sign-out");
    assert!(!actions(&runtime).iter().any(
        |one| matches!(one, Action::Call { call, .. } if call.method == "provider.auth.logout")
    ));
    say_to(&mut runtime, "sign-out-yes");
    let (_, payload) = asked(&runtime, "provider.auth.logout");
    assert_eq!(payload, json!({"instanceId": "codex"}));
}

#[test]
fn a_code_to_type_elsewhere_and_fields_to_fill_in() {
    let mut runtime = scene("sign-in");
    let stream = followed(&runtime, "claudeAgent");
    let mut device = state("waiting");
    device["flowId"] = "flow-2".into();
    device["interaction"] = json!({"type": "deviceCode", "id": "d", "url": "https://example.com/d",
        "userCode": "AB12-CD34"});
    told(&mut runtime, stream, device);
    let clipboard = rune::clipboard::memory();
    runtime.use_clipboard(&clipboard);
    click(&mut runtime, "sign-in-copy-code");
    let copied = clipboard.text().map(|text| text.to_string());
    assert_eq!(copied.as_deref(), Some("AB12-CD34"));

    let mut fields = state("waiting");
    fields["flowId"] = "flow-3".into();
    fields["interaction"] = json!({"type": "credentials", "id": "c",
        "fields": [{"name": "apiKey", "label": "API key", "secret": true}]});
    told(&mut runtime, stream, fields);
    runtime.click("sign-in-field-0");
    for letter in "sk-invented".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(!all_said(&runtime).contains("sk-invented"));
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "provider.auth.respond");
    assert_eq!(
        payload["response"],
        json!({"type": "credentials", "values": {"apiKey": "sk-invented"}})
    );
    assert!(!format!("{:?}", actions(&runtime)).contains("sk-invented"));
}

fn type_in(runtime: &mut Runtime<App>, key: &str, words: &str) {
    runtime.click(key);
    for letter in words.chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The waiting attempt of the scene "sign-in", told over its stream.
fn waiting_scene() -> (Runtime<App>, u64) {
    let mut runtime = scene("sign-in");
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, waiting());
    (runtime, stream)
}

fn typed(runtime: &Runtime<App>) -> String {
    main_of(runtime).sign_in_code().text.to_string()
}

#[test]
fn a_change_of_account_that_did_not_happen_is_not_called_done() {
    let mut runtime = scene("account");
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, state("idle"));
    click(&mut runtime, "account-sign-in");
    let (number, _) = asked(&runtime, "provider.auth.start");
    told(&mut runtime, stream, waiting());
    answered(&mut runtime, number, waiting());
    // The server came back without the attempt: the old account is still in use.
    heard(
        &mut runtime,
        Event::Streamed {
            number: stream,
            news: News::Again,
        },
    );
    told(&mut runtime, stream, state("idle"));
    assert!(runtime.find("sign-in-done").is_none());
    assert!(runtime.find("sign-in-start").is_some());
    told(&mut runtime, stream, state("succeeded"));
    assert!(runtime.find("sign-in-done").is_some());
}

#[test]
fn a_late_answer_does_not_bring_an_ended_attempt_back() {
    let (mut runtime, stream) = waiting_scene();
    type_in(&mut runtime, "sign-in-code", CODE);
    click(&mut runtime, "sign-in-continue");
    let (number, _) = asked(&runtime, "provider.auth.complete");
    let mut failed = state("failed");
    failed["message"] = "Claude Code could not finish sign-in. Start sign-in again.".into();
    told(&mut runtime, stream, failed);
    let mut verifying = state("verifying");
    verifying["flowId"] = "flow-1".into();
    answered(&mut runtime, number, verifying);
    assert!(runtime.find("sign-in-working").is_none());
    assert!(runtime.find("sign-in-start").is_some());
}

#[test]
fn a_refused_code_can_be_corrected() {
    let (mut runtime, _) = waiting_scene();
    type_in(&mut runtime, "sign-in-code", "wrong");
    click(&mut runtime, "sign-in-continue");
    let (number, _) = asked(&runtime, "provider.auth.complete");
    let answer = Err(talia_native_client::Refusal {
        tag: "ProviderSetupError".to_owned(),
        text: "Paste the code that claude.ai shows, then try again.".to_owned(),
    });
    heard(&mut runtime, Event::Answered { number, answer });
    assert!(all_said(&runtime).contains("Paste the code that claude.ai shows"));
    assert_eq!(typed(&runtime), "wrong");
    assert!(runtime.find("sign-in-continue").is_some());
}

#[test]
fn a_connection_lost_in_the_middle_keeps_what_was_typed_for_the_same_attempt() {
    let (mut runtime, stream) = waiting_scene();
    type_in(&mut runtime, "sign-in-code", "half");
    let again = Event::Streamed {
        number: stream,
        news: News::Again,
    };
    heard(&mut runtime, again);
    assert!(runtime.find("sign-in-code").is_none());
    told(&mut runtime, stream, waiting());
    assert_eq!(typed(&runtime), "half");
    // Another attempt, or none, has nothing to do with it.
    told(&mut runtime, stream, state("idle"));
    told(&mut runtime, stream, waiting());
    assert_eq!(typed(&runtime), "");
}

#[test]
fn another_provider_does_not_get_what_was_typed() {
    let (mut runtime, _) = waiting_scene();
    type_in(&mut runtime, "sign-in-code", CODE);
    click(&mut runtime, "sign-in-close");
    click(&mut runtime, "settings-back");
    click(&mut runtime, "provider-codex");
    assert!(typed(&runtime).is_empty());
    click(&mut runtime, "settings-back");
    click(&mut runtime, "provider-claudeAgent");
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, waiting());
    click(&mut runtime, "account-continue");
    assert!(typed(&runtime).is_empty());
    assert!(!actions(&runtime).iter().any(
        |one| matches!(one, Action::Call { call, .. } if call.method == "provider.auth.complete")
    ));
}

#[test]
fn a_provider_without_a_way_to_sign_in_has_no_account() {
    let mut runtime = scene("account");
    // The scene's Codex says nothing about its setup, as talia sends an enabled Cursor.
    click(&mut runtime, "settings-back");
    click(&mut runtime, "provider-codex");
    assert!(runtime.find("account").is_none());
    click(&mut runtime, "settings-back");
    click(&mut runtime, "provider-claudeAgent");
    assert!(runtime.find("account").is_some());
}

#[test]
fn a_provider_that_goes_takes_its_dialog_with_it() {
    let (mut runtime, stream) = waiting_scene();
    let mut without = config(false);
    without["providers"]
        .as_array_mut()
        .expect("a list")
        .remove(0);
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .set_config(&without)
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).sign_in_dialog().is_none());
    assert!(unfollowed(&runtime, stream));
    // It comes back and can be signed in.
    configured(&mut runtime, false);
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, state("idle"));
    click(&mut runtime, "account-sign-in");
    let (_, payload) = asked(&runtime, "provider.auth.start");
    assert_eq!(payload["instanceId"], "claudeAgent");
}

/// The way that is chosen on the page is the one that is started, while the server offers it.
#[test]
fn the_way_to_sign_in_is_chosen_on_the_page_of_the_account() {
    let started = |offered: bool| {
        let mut runtime = scene("account");
        configured(&mut runtime, false);
        let stream = followed(&runtime, "claudeAgent");
        told(&mut runtime, stream, state("idle"));
        crate::providers::pick(&mut runtime, "sign-in-method", "Anthropic Console");
        assert_eq!(main_of(&runtime).sign_in_method(), Some("console"));
        if !offered {
            let mut fewer = state("idle");
            let ways = fewer["methods"].as_array_mut().expect("the ways");
            ways.retain(|one| one["id"] != "console");
            told(&mut runtime, stream, fewer);
        }
        click(&mut runtime, "account-sign-in");
        assert!(runtime.find("sign-in").is_some(), "the dialog goes on");
        asked(&runtime, "provider.auth.start").1
    };
    assert_eq!(
        started(true),
        json!({"instanceId": "claudeAgent", "callbackMode": "client", "methodId": "console"})
    );
    // Else it is the provider's own choice, as the select says then.
    assert_eq!(
        started(false),
        json!({"instanceId": "claudeAgent", "callbackMode": "client"})
    );
    // An attempt that began elsewhere closes the list, and it stays closed after it.
    let mut runtime = scene("account");
    configured(&mut runtime, false);
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, state("idle"));
    click(&mut runtime, "sign-in-method-trigger");
    assert!(main_of(&runtime).methods_open());
    told(&mut runtime, stream, state("starting"));
    told(&mut runtime, stream, state("idle"));
    assert!(!main_of(&runtime).methods_open());
    // With one way there is nothing to choose.
    let mut runtime = scene("account");
    configured(&mut runtime, false);
    let stream = followed(&runtime, "claudeAgent");
    let mut one = state("idle");
    one["methods"].as_array_mut().expect("the ways").truncate(1);
    told(&mut runtime, stream, one);
    assert!(runtime.find("sign-in-method-trigger").is_none());
}

#[test]
fn a_page_that_asks_for_consent_opens_after_the_server_took_it() {
    let (mut runtime, stream) = waiting_scene();
    let mut consent = waiting();
    consent["interaction"]["requiresConsent"] = true.into();
    told(&mut runtime, stream, consent);
    click(&mut runtime, "sign-in-open");
    assert!(runtime.take_url_requests().is_empty());
    let (number, payload) = asked(&runtime, "provider.auth.respond");
    assert_eq!(
        payload["response"],
        json!({"type": "browser", "action": "accept"})
    );
    answered(&mut runtime, number, state("waiting"));
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert_eq!(runtime.take_url_requests(), [LINK]);
}

#[test]
fn a_page_that_cannot_be_opened_is_said() {
    let (mut runtime, stream) = waiting_scene();
    let mut bad = waiting();
    bad["interaction"]["url"] = "https://claude.ai/a page".into();
    told(&mut runtime, stream, bad);
    click(&mut runtime, "sign-in-open");
    assert!(all_said(&runtime).contains("Could not open the sign-in page."));
}

/// A `claude` that signs in with an invented code and is the repository's scripted one otherwise.
fn claude_that_signs_in(home: &Home) {
    let settings = home.path().join("base/userdata/settings.json");
    let written = std::fs::read_to_string(&settings).expect("the settings");
    let written: Value = serde_json::from_str(&written).expect("JSON");
    let real = written["providerInstances"]["claudeAgent"]["config"]["binaryPath"]
        .as_str()
        .expect("a program")
        .to_owned();
    let script = home.path().join("claude-login");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
here=$(dirname "$0")
case "$1 $2" in
"auth login")
  echo "If the browser didn't open, visit:"
  echo 'https://claude.ai/oauth/authorize?invented=1'
  IFS= read -r code || exit 1
  printf '%s' "$code" > "$here/received"
  [ "$code" = '{CODE}' ] ;;
"auth status") echo '{{"loggedIn":true}}' ;;
*) exec '{real}' "$@" ;;
esac
"#
        ),
    )
    .expect("the script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).expect("to run it");
    let changed = json!({"providerInstances": {"claudeAgent": {
        "driver": "claudeAgent", "enabled": true,
        "config": {"binaryPath": script.display().to_string()},
    }}});
    std::fs::write(&settings, changed.to_string()).expect("the settings");
}

/// Whether the control of this key stands on the screen as one that cannot be pressed.
fn disabled(runtime: &Runtime<App>, key: &str) -> Option<bool> {
    let found =
        { runtime.elements().into_iter() }.find(|element| element.key.as_deref() == Some(key));
    found.map(|element| element.disabled)
}

/// Presses a control once the screen shows that it can be pressed: the state can be ahead of
/// the last frame, and a press on the old one is lost.
fn press(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| {
        disabled(runtime, key) == Some(false)
    });
    runtime.click(key);
    runtime.frame(FRAME);
}

#[test]
fn a_real_server_signs_claude_in() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    claude_that_signs_in(&home);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the server's providers", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.sign_in_subject("claudeAgent").is_some())
    });
    runtime.click("open-settings");
    until(&mut runtime, "the settings", |runtime| {
        runtime.find("nav-providers").is_some()
    });
    runtime.click("nav-providers");
    until(&mut runtime, "the list", |runtime| {
        runtime.find("provider-claudeAgent").is_some()
    });
    runtime.click("provider-claudeAgent");
    // The ways to sign in come with a later state, and nothing starts before it.
    until(&mut runtime, "the ways to sign in", |runtime| {
        let auth = runtime
            .state
            .main()
            .and_then(|main| main.auth("claudeAgent"));
        auth.is_some_and(|auth| auth.methods.is_some())
    });
    press(&mut runtime, "account-sign-in");
    until(&mut runtime, "the link and the field", |runtime| {
        runtime.find("sign-in-code").is_some()
    });
    runtime.click("sign-in-open");
    runtime.frame(FRAME);
    assert_eq!(runtime.take_url_requests(), [LINK]);
    runtime.click("sign-in-code");
    enter(&mut runtime, CODE);
    until(&mut runtime, "the sign-in", |runtime| {
        runtime.find("sign-in-done").is_some()
    });
    let received = std::fs::read_to_string(home.path().join("received")).expect("the code");
    assert_eq!(received, CODE);
    drop(server);
}

#[test]
fn a_provider_that_cannot_be_used_is_said_with_the_way_on() {
    let mut runtime = scene("signed-out");
    let claude = |runtime: &mut Runtime<App>, change: Value| {
        let mut all = config(false);
        let providers = all["providers"].as_array_mut().expect("providers");
        let one = { providers.iter_mut() }
            .find(|one| one["instanceId"] == "claudeAgent")
            .expect("Claude");
        for (key, value) in change.as_object().expect("parts") {
            one[key] = value.clone();
        }
        let main = runtime.state.main_mut().expect("the main screen");
        main.set_config(&all);
        settle(runtime);
    };
    let title = |runtime: &Runtime<App>| {
        let elements = runtime.elements().into_iter();
        let mut notices = elements.filter(|one| one.key.as_deref() == Some("signed-out"));
        notices.next().and_then(|one| one.label)
    };

    // A version that is known to be broken: its settings, or another look.
    claude(
        &mut runtime,
        json!({"status": "ready", "version": "1.0.0", "auth": {"status": "authenticated"},
            "displayName": "Claude",
            "compatibilityAdvisory": {"status": "broken", "message": "Update it."}}),
    );
    assert_eq!(
        title(&runtime).as_deref(),
        Some("Claude 1.0.0 is known to be broken. Update it.")
    );
    crate::stands(&mut runtime);
    click(&mut runtime, "signed-out-refresh");
    let (_, payload) = asked(&runtime, "server.refreshProviders");
    assert_eq!(payload["instanceId"], "claudeAgent");
    crate::stands(&mut runtime);
    click(&mut runtime, "provider-setup");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .close_settings();
    settle(&mut runtime);

    // Its program is missing.
    claude(
        &mut runtime,
        json!({"status": "error", "installed": false, "displayName": "Claude",
            "setup": {"canInstall": true}}),
    );
    assert!(title(&runtime).is_some_and(|title| title.starts_with("Claude is not set up on")));
    assert!(runtime.find("signed-out-refresh").is_none());
    crate::stands(&mut runtime);
    click(&mut runtime, "signed-out-dismiss");
    assert_eq!(title(&runtime), None);
}

#[test]
fn open_terminal_of_the_notice_opens_one_in_the_folder_of_a_new_thread() {
    let mut runtime = scene("signed-out");
    let main = runtime.state.main_mut().expect("the main screen");
    main.new_thread();
    let mut all = config(false);
    let providers = all["providers"].as_array_mut().expect("providers");
    for one in providers {
        one["setup"] = json!({});
    }
    main.set_config(&all);
    settle(&mut runtime);
    let row = main_of(&runtime).thread_row().expect("the new thread");
    let (id, folder) = (row.id.clone(), row.root.clone());
    let project = { main_of(&runtime).view.shell.projects.iter() }
        .any(|project| project.workspace_root == folder);
    assert!(project && !folder.is_empty(), "{folder:?}");

    let opened = |runtime: &Runtime<App>| {
        let actions = actions(runtime).iter();
        let opened = actions.filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "terminal.open" => {
                Some(call.payload.clone())
            }
            _ => None,
        });
        opened.collect::<Vec<_>>()
    };
    crate::stands(&mut runtime);
    click(&mut runtime, "provider-terminal");
    let first = opened(&runtime);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["threadId"], id);
    assert_eq!(first[0]["cwd"], folder);
    // The caret is in it, as `setTerminalOpen(true)` leaves it in the web app.
    let screen = format!("screen:{}", first[0]["terminalId"].as_str().expect("an id"));
    let held = runtime.elements().into_iter().find(|one| one.focused);
    assert_eq!(held.and_then(|one| one.key), Some(screen));
    // Pressed again it is the same one.
    crate::stands(&mut runtime);
    click(&mut runtime, "provider-terminal");
    assert_eq!(opened(&runtime).len(), 1);
}
