//! "Pull request sharing": the page that says which machines take part, and where a pull request
//! call then goes.

use std::path::Path;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::pages::Page as Over;
use talia_native::app::settings::Page;
use talia_native::app::{App, Server};
use talia_native::{SIZE, pulls_scenes, scenes};
use talia_native_client::Action;
use talia_native_client::client::Event;

use crate::{scene_with, settle};

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";

fn open(folder: &Path, name: &str) -> Runtime<App> {
    scene_with(folder.to_owned(), name, SIZE, || scenes::NOW)
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().iter().any(|one| {
        [&one.label, &one.text]
            .iter()
            .any(|said| said.as_deref().is_some_and(|said| said.contains(words)))
    })
}

fn choose(runtime: &mut Runtime<App>, machine: &str, value: &str) {
    let list = format!("sharing-permission:{machine}");
    press(runtime, &format!("{list}-trigger"));
    press(runtime, &format!("{list}-option-{value}"));
}

fn poll(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The calls of this method that the machine's screen has sent.
fn asked(runtime: &mut Runtime<App>, machine: &str, method: &str) -> Vec<(u64, Value)> {
    let main = runtime.state.screen_of_mut(machine).expect("the machine");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

/// Answers every call of this method that the machine was sent (the page asks for several things
/// at once, and each is routed by itself), and says what they were sent with.
fn answer(runtime: &mut Runtime<App>, machine: &str, method: &str, value: Value) -> Vec<Value> {
    let calls = asked(runtime, machine, method);
    assert!(!calls.is_empty(), "{machine} was not asked {method}");
    let mut payloads = Vec::new();
    for (number, payload) in calls {
        let machine = machine.to_owned();
        let value = value.clone();
        runtime.update(move |app, _| {
            let main = app.screen_of_mut(&machine).expect("the machine");
            main.heard(Event::Answered {
                number,
                answer: Ok(value),
            });
        });
        payloads.push(payload);
    }
    settle(runtime);
    poll(runtime);
    payloads
}

#[test]
fn the_page_says_who_shares_and_keeps_it_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path(), "spread-settings");
    assert!(says(&runtime, "Pull request sharing"));
    assert!(says(&runtime, "Off"));
    assert!(runtime.find("sharing:env-tower").is_none());
    press(&mut runtime, "sharing-head");
    assert!(says(&runtime, "This applies only to this device."));
    assert!(runtime.find("sharing:env-tower").is_some());

    choose(&mut runtime, TOWER, "read");
    assert!(says(&runtime, "Tower read PRs"));
    choose(&mut runtime, DESK, "read-write");
    assert!(says(&runtime, "Desk read and act"));

    drop(runtime);
    let mut runtime = open(folder.path(), "spread-settings");
    assert!(says(&runtime, "Tower read PRs"));
    assert!(says(&runtime, "Desk read and act"));
    press(&mut runtime, "sharing-head");
    choose(&mut runtime, TOWER, "off");
    choose(&mut runtime, DESK, "off");

    drop(runtime);
    let runtime = open(folder.path(), "spread-settings");
    assert!(!says(&runtime, "Tower read PRs"));
    assert!(says(&runtime, "Off"));
}

#[test]
fn a_pull_request_is_read_on_the_trusted_machine_until_it_is_turned_off() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path(), "spread-settings");
    press(&mut runtime, "sharing-head");
    choose(&mut runtime, TOWER, "read");
    choose(&mut runtime, DESK, "read");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_settings();
        main.open_page(Over::Pulls);
        pulls_scenes::answer(main);
    });
    settle(&mut runtime);
    press(&mut runtime, "pull:github.com:Harbour/Lighthouse#44");
    poll(&mut runtime);

    // Desk is asked which account it uses, Tower whether it uses the same, then Tower reads.
    assert!(asked(&mut runtime, DESK, "pullRequests.detail").is_empty());
    let account = json!({"host": "github.com", "accountId": "account", "provider": "github",
        "projectTitle": "Lighthouse", "workspaceRoot": "/w/lighthouse"});
    let routed = answer(&mut runtime, DESK, "pullRequests.routing", account.clone());
    assert!(routed.iter().any(|one| one["number"] == 44), "{routed:?}");
    answer(&mut runtime, TOWER, "pullRequests.routingIdentity", account);
    let read = answer(
        &mut runtime,
        TOWER,
        "pullRequests.detail",
        pulls_scenes::detail(),
    );
    assert_eq!(read[0]["expectedAccountId"], "account", "{read:?}");
    assert!(says(&runtime, "After a power cut the lamp stayed dark."));
    assert!(asked(&mut runtime, DESK, "pullRequests.detail").is_empty());

    // Turned off, the next one is read where it is asked.
    let count = asked(&mut runtime, TOWER, "pullRequests.detail").len();
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_settings(Page::Links);
    });
    settle(&mut runtime);
    press(&mut runtime, "sharing-head");
    choose(&mut runtime, TOWER, "off");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_settings();
    });
    settle(&mut runtime);
    press(&mut runtime, "pull:github.com:Harbour/Lighthouse#42");
    poll(&mut runtime);
    assert!(!asked(&mut runtime, DESK, "pullRequests.detail").is_empty());
    assert_eq!(
        asked(&mut runtime, TOWER, "pullRequests.detail").len(),
        count
    );
}
