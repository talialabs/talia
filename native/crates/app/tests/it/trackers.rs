//! Settings → Source control: tokens of a host and accounts of the trackers.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with, trackers_scenes};
use talia_native_client::{Action, Refusal, Store, trackers};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

const SECRET: &str = "ghp_invented0123456789";

fn sent(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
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
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// Everything the window says, and everything the app would print of it.
fn shown(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|one| one.accessible_name)
        .any(|name| name.contains(words))
}

fn type_token(runtime: &mut Runtime<App>, token: &str) {
    press(runtime, "token");
    for letter in token.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Turns the wheel to the foot of the page.
fn down(runtime: &mut Runtime<App>) {
    runtime.wheel(700.0, 400.0, -2000.0);
    settle(runtime);
}

fn typed(runtime: &Runtime<App>) -> String {
    let form = main_of(runtime).tracker_form().expect("a form");
    form.token.text.clone()
}

#[test]
fn the_page_is_reached_from_the_settings_and_says_how_things_stand() {
    let mut runtime = scene("settings");
    press(&mut runtime, "nav-source-control");
    assert_eq!(sent(&runtime, trackers::DISCOVER).len(), 1);
    assert_eq!(sent(&runtime, trackers::LIST).len(), 1);
    assert!(says(&runtime, "Looking at the server…"));
    answer(
        &mut runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::found()),
    );
    answer(
        &mut runtime,
        trackers::LIST,
        Ok(trackers_scenes::accounts()),
    );
    assert!(says(&runtime, "Signed in as octo-keeper"));
    assert!(says(&runtime, "Not installed"));
    assert!(says(&runtime, "Connected as mira@example.com"));
    assert!(says(&runtime, "Linear did not accept the key."));
    // GitLab keeps no token here: nothing to press.
    assert!(runtime.find("host:gitlab").is_none());
}

#[test]
fn a_token_is_typed_hidden_sent_once_and_gone_from_the_field() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    assert_eq!(typed(&runtime), SECRET);
    assert!(!shown(&runtime).contains(SECRET));
    press(&mut runtime, "save-token");
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["patch"]["sourceControlHosts"]["github"]["tokens"],
        json!({"github.com": SECRET})
    );
    assert_eq!(typed(&runtime), "");
    assert!(!format!("{:?}", actions(&runtime)).contains(SECRET));
    let refused = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: json!({"detail": format!("Could not write {SECRET}.")}).to_string(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refused));
    assert!(says(&runtime, "Could not write …."));
    assert!(!shown(&runtime).contains(SECRET));
}

#[test]
fn without_a_connection_the_press_fails_beside_the_field() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "save-token");
    let refused = Refusal {
        tag: "NotReached".to_owned(),
        text: "Not connected.".to_owned(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refused));
    assert!(says(&runtime, "Not connected."));
    assert_eq!(typed(&runtime), "");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 1);
}

#[test]
fn closing_the_settings_drops_what_was_typed() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "close-settings");
    assert!(main_of(&runtime).tracker_form().is_none());
}

#[test]
fn a_new_account_is_connected_with_its_fields() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "tracker:jira:");
    // Jira's form opens at the foot of the page.
    down(&mut runtime);
    press(&mut runtime, "field:site");
    enter(&mut runtime, "harbour.atlassian.net");
    settle(&mut runtime);
    type_token(&mut runtime, SECRET);
    down(&mut runtime);
    press(&mut runtime, "save-token");
    assert!(says(&runtime, "Enter the email first."));
    assert!(sent(&runtime, trackers::CONNECT).is_empty());
    down(&mut runtime);
    press(&mut runtime, "field:email");
    enter(&mut runtime, "keeper@example.com");
    settle(&mut runtime);
    // Return in the last field sends, as the token is typed already.
    let calls = sent(&runtime, trackers::CONNECT);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["tracker"], "jira");
    assert_eq!(calls[0]["token"], SECRET);
    assert_eq!(calls[0]["fields"]["email"], "keeper@example.com");
    assert!(calls[0].get("addAccount").is_none());

    runtime.wheel(700.0, 400.0, 2000.0);
    settle(&mut runtime);
    press(&mut runtime, "add:linear");
    down(&mut runtime);
    type_token(&mut runtime, "lin_api_other");
    down(&mut runtime);
    press(&mut runtime, "save-token");
    let calls = sent(&runtime, trackers::CONNECT);
    assert_eq!(calls[1]["addAccount"], true);
    assert_eq!(calls[1]["tracker"], "linear");
    answer(&mut runtime, trackers::CONNECT, Ok(json!({})));
    assert!(main_of(&runtime).tracker_form().is_none());
    assert_eq!(sent(&runtime, trackers::LIST).len(), 2);
}

#[test]
fn a_removal_is_asked_first_and_names_what_it_was_asked_for() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "host:github");
    press(&mut runtime, "remove:token:github:github.com");
    assert!(sent(&runtime, "server.updateSettings").is_empty());
    press(&mut runtime, "remove-no:token:github:github.com");
    assert!(runtime.find("remove-question").is_none());
    press(&mut runtime, "remove:token:github:github.com");
    press(&mut runtime, "remove-yes:token:github:github.com");
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(
        calls[0]["patch"]["sourceControlHosts"]["github"]["tokens"],
        json!({"github.com": ""})
    );

    press(&mut runtime, "tracker:linear:a2");
    press(&mut runtime, "remove:account:linear:a2:");
    press(&mut runtime, "remove-yes:account:linear:a2:");
    let calls = sent(&runtime, trackers::CONNECT);
    assert_eq!(
        calls[0],
        json!({"tracker": "linear", "accountId": "a2", "token": null})
    );
}

#[test]
fn a_question_goes_when_its_account_changes_under_it() {
    let mut runtime = scene("source-control-remove");
    let yes = "remove-yes:account:linear::mira@example.com";
    assert!(runtime.find(yes).is_some());
    let mut other = trackers_scenes::accounts();
    other["trackers"][0]["account"] = json!("juno@example.com");
    let main = runtime.state.main_mut().expect("the main screen");
    main.read_accounts();
    answer(&mut runtime, trackers::LIST, Ok(other));
    assert!(runtime.find(yes).is_none());
    assert!(runtime.find("remove-question").is_none());
    assert!(sent(&runtime, trackers::CONNECT).is_empty());
}

fn script(path: &Path, words: &str) {
    std::fs::write(path, words).expect("a script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(path, run).expect("a program");
}

/// A `gh` that says it is signed in as `octo-keeper` and reaches nothing.
fn quiet_gh(home: &Home) {
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    script(
        &bin.join("gh"),
        "#!/bin/sh\ncase \"$1\" in\n  --version) echo 'gh version 2.90.0 (2026-01-01)' ;;\n  \
         auth) echo '{\"hosts\":{\"github.com\":[{\"state\":\"success\",\"active\":true,\
         \"host\":\"github.com\",\"login\":\"octo-keeper\",\"tokenSource\":\"keyring\"}]}}' ;;\n  \
         *) exit 1 ;;\nesac\n",
    );
}

/// The files under the server's folder that hold `words`.
fn holding(folder: &Path, words: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding(&path, words));
        } else if std::fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(words.len())
                .any(|part| part == words.as_bytes())
        }) {
            found.push(path.display().to_string());
        }
    }
    found
}

#[test]
fn a_token_is_kept_by_a_real_server_and_taken_away_again() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    quiet_gh(&home);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );
    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    until(&mut runtime, "the settings", shows("open-settings"));
    runtime.click("open-settings");
    until(&mut runtime, "the sections", shows("nav-source-control"));
    runtime.click("nav-source-control");
    until(&mut runtime, "what the server finds", |runtime| {
        says(runtime, "Signed in as octo-keeper")
    });
    until(&mut runtime, "the trackers", shows("tracker:linear:"));

    runtime.click("host:github");
    until(&mut runtime, "the form", shows("token"));
    runtime.click("token");
    runtime.frame(FRAME);
    enter(&mut runtime, SECRET);
    let saved = "remove:token:github:github.com";
    until(&mut runtime, "the saved token", shows(saved));
    assert!(!shown(&runtime).contains(SECRET));
    let base = home.path().join("base");
    let kept = holding(&base, SECRET);
    assert!(kept.len() == 1 && kept[0].contains("secrets"), "{kept:?}");
    assert!(holding(&home.path().join("home"), SECRET).is_empty());

    runtime.click(saved);
    let yes = "remove-yes:token:github:github.com";
    until(&mut runtime, "the question", shows(yes));
    runtime.click(yes);
    until(&mut runtime, "the token gone", |runtime| {
        runtime.find(saved).is_none()
    });
    assert!(holding(&base, SECRET).is_empty());
    drop(runtime);
    tokio.block_on(server.kill());
}
