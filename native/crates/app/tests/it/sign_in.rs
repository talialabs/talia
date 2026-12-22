//! Signing a provider in again.

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt as _;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::sign_in_scenes::{config, state, waiting};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, News, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// A code as claude.ai would show one, invented.
const CODE: &str = "invented-code#for-a-test";

thread_local! {
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// The last call of `method`, with its number.
fn asked(runtime: &Runtime<App>, method: &str) -> (u64, Value) {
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
fn followed(runtime: &Runtime<App>, instance: &str) -> u64 {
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

fn answered(runtime: &mut Runtime<App>, number: u64, answer: Value) {
    let answer = Ok(answer);
    heard(runtime, Event::Answered { number, answer });
}

fn configured(runtime: &mut Runtime<App>, signed_in: bool) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config(signed_in));
    settle(runtime);
}

/// Everything the window says, to look for what it must not say.
fn all_said(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

#[test]
fn the_notice_leads_to_a_sign_in_that_takes_the_code() {
    let mut runtime = scene("signed-out");
    runtime.state.open_link = |_, link| {
        OPENED.with(|opened| opened.borrow_mut().push(link.to_owned()));
        true
    };
    assert!(runtime.find("signed-out").is_some());
    click(&mut runtime, "signed-out-set-up");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Providers));
    let stream = followed(&runtime, "claudeAgent");
    told(&mut runtime, stream, state("idle"));

    click(&mut runtime, "account-sign-in");
    // Three ways to sign in: nothing starts until "Sign in" is pressed.
    assert!(!actions(&runtime).iter().any(
        |one| matches!(one, Action::Call { call, .. } if call.method == "provider.auth.start")
    ));
    click(&mut runtime, "sign-in-start");
    let (number, payload) = asked(&runtime, "provider.auth.start");
    assert_eq!(
        payload,
        json!({"instanceId": "claudeAgent", "callbackMode": "client"})
    );
    answered(&mut runtime, number, waiting());

    click(&mut runtime, "sign-in-open");
    OPENED.with(|opened| {
        assert_eq!(
            opened.borrow().as_slice(),
            ["https://claude.ai/oauth/authorize?invented=1"]
        );
    });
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

    let mut verifying = state("verifying");
    verifying["flowId"] = "flow-1".into();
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
    click(&mut runtime, "sign-in-start");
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
    answered(&mut runtime, number, state("cancelled"));
    assert!(runtime.find("sign-in").is_none());
    assert!(runtime.find("account-sign-in").is_some());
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
    click(&mut runtime, "sign-out-yes");
    let (_, payload) = asked(&runtime, "provider.auth.logout");
    assert_eq!(payload, json!({"instanceId": "claudeAgent"}));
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
    click(&mut runtime, "sign-in-connect");
    let (_, payload) = asked(&runtime, "provider.auth.respond");
    assert_eq!(
        payload["response"],
        json!({"type": "credentials", "values": {"apiKey": "sk-invented"}})
    );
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
    runtime.state.open_link = |_, link| {
        OPENED.with(|opened| opened.borrow_mut().push(link.to_owned()));
        true
    };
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
    let ready = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.auth("claudeAgent").is_some())
    };
    until(&mut runtime, "the account's state", ready);
    runtime.click("account-sign-in");
    until(&mut runtime, "the dialog", |runtime| {
        runtime.find("sign-in-start").is_some()
    });
    runtime.click("sign-in-start");
    until(&mut runtime, "the link and the field", |runtime| {
        runtime.find("sign-in-code").is_some()
    });
    runtime.click("sign-in-open");
    // This app is on the server's own machine.
    OPENED.with(|opened| {
        assert_eq!(
            opened.borrow().as_slice(),
            ["https://claude.ai/oauth/authorize?invented=1"]
        );
    });
    runtime.click("sign-in-code");
    enter(&mut runtime, CODE);
    until(&mut runtime, "the sign-in", |runtime| {
        runtime.find("sign-in-done").is_some()
    });
    let received = std::fs::read_to_string(home.path().join("received")).expect("the code");
    assert_eq!(received, CODE);
    drop(server);
}
