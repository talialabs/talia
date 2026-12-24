//! "Pull request sharing": the page that says which machines take part, and where a pull request
//! call then goes.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::Path;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page as Over;
use talia_native::app::settings::Page;
use talia_native::app::{App, Server};
use talia_native::pull_review_scenes::{talk_activity, talk_detail};
use talia_native::{SIZE, pulls_scenes, scenes};
use talia_native_client::client::Event;
use talia_native_client::{Action, Refusal, Store};

use crate::threads::wait_out_a_double_click;
use crate::{scene_with, settle};

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";

thread_local! {
    static LATER: Cell<i64> = const { Cell::new(0) };
}

fn open(folder: &Path, name: &str) -> Runtime<App> {
    scene_with(folder.to_owned(), name, SIZE, || scenes::NOW + LATER.get())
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
    let mut identity = account;
    let fields = identity.as_object_mut().expect("an account");
    fields.retain(|name, _| !matches!(name.as_str(), "projectTitle" | "workspaceRoot"));
    answer(
        &mut runtime,
        TOWER,
        "pullRequests.routingIdentity",
        identity,
    );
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

/// The page of pull request #44, asked for by the shown machine.
fn open_pull(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_settings();
        main.open_page(Over::Pulls);
        pulls_scenes::answer(main);
    });
    settle(runtime);
    press(runtime, "pull:github.com:Harbour/Lighthouse#44");
    poll(runtime);
}

/// Every pull request call a machine's screen has sent.
fn calls(runtime: &mut Runtime<App>, machine: &str) -> Vec<(u64, &'static str)> {
    let main = runtime.state.screen_of_mut(machine).expect("the machine");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method.starts_with("pullRequests.") => {
            Some((*number, call.method))
        }
        _ => None,
    });
    sent.collect()
}

type Reply = Result<Value, Refusal>;

/// What the machines say to whatever they are asked, until they are asked nothing new. The other
/// machine takes a change only when the desk has refused it, and then cannot reach the host.
fn drive(runtime: &mut Runtime<App>, told: &mut HashSet<(&'static str, u64)>) {
    let account = json!({"host": "github.com", "accountId": "account", "provider": "github",
        "projectTitle": "Lighthouse", "workspaceRoot": "/w/lighthouse"});
    let failed = |operation: &str| {
        Err(Refusal {
            tag: "PullRequestOperationError".to_owned(),
            text: json!({"operation": operation,
                "detail": "Could not reach GitHub at github.com."})
            .to_string(),
        })
    };
    loop {
        poll(runtime);
        let mut moved = false;
        for machine in [DESK, TOWER] {
            for (number, method) in calls(runtime, machine) {
                if told.contains(&(machine, number)) {
                    continue;
                }
                let reply: Reply = match method {
                    "pullRequests.routing" => Ok(account.clone()),
                    "pullRequests.routingIdentity" => Ok(json!({"host": "github.com",
                        "accountId": "account", "provider": "github"})),
                    "pullRequests.invalidate" | "pullRequests.reportState" => Ok(Value::Null),
                    "pullRequests.detail" => Ok(talk_detail()),
                    "pullRequests.activity" => Ok(talk_activity()),
                    "pullRequests.comment" | "pullRequests.runAction" if machine == DESK => {
                        failed("routeIdentity")
                    }
                    "pullRequests.comment" | "pullRequests.runAction" => failed("write"),
                    _ => continue,
                };
                told.insert((machine, number));
                moved = true;
                runtime.update(move |app, _| {
                    let main = app.screen_of_mut(machine).expect("the machine");
                    main.heard(Event::Answered {
                        number,
                        answer: reply,
                    });
                });
                settle(runtime);
            }
        }
        if !moved {
            return;
        }
    }
}

fn notices(runtime: &mut Runtime<App>) -> Vec<(String, Option<String>)> {
    let main = runtime.state.main_mut().expect("the main screen");
    let said = main.notices_said().into_iter();
    said.map(|(_, title, text)| (title, text)).collect()
}

fn sent_to(runtime: &mut Runtime<App>, machine: &str, method: &str) -> usize {
    asked(runtime, machine, method).len()
}

fn trust_both(runtime: &mut Runtime<App>) {
    press(runtime, "sharing-head");
    choose(runtime, TOWER, "read-write");
    choose(runtime, DESK, "read-write");
}

/// Scrolls the page to the control, then presses it.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    if !(100.0..750.0).contains(&found.1) {
        runtime.wheel(1100.0, 450.0, 450.0 - found.1);
        settle(runtime);
    }
    press(runtime, key);
}

fn write_comment(runtime: &mut Runtime<App>) {
    reach(runtime, "pull-draft");
    for letter in "Seen.".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
    reach(runtime, "pull-send");
}

#[test]
fn a_change_another_machine_may_have_made_is_not_called_a_failure() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path(), "spread-settings");
    trust_both(&mut runtime);
    open_pull(&mut runtime);
    let mut told = HashSet::new();
    drive(&mut runtime, &mut told);

    write_comment(&mut runtime);
    drive(&mut runtime, &mut told);
    assert_eq!(sent_to(&mut runtime, DESK, "pullRequests.comment"), 1);
    assert_eq!(sent_to(&mut runtime, TOWER, "pullRequests.comment"), 1);
    let said = notices(&mut runtime);
    assert!(
        said.iter()
            .any(|one| one.0 == "No answer came; it may have been done"),
        "{said:?}"
    );

    reach(&mut runtime, "pull-merge");
    LATER.set(LATER.get() + 800);
    wait_out_a_double_click(&mut runtime);
    poll(&mut runtime);
    reach(&mut runtime, "pull-merge");
    drive(&mut runtime, &mut told);
    assert_eq!(sent_to(&mut runtime, TOWER, "pullRequests.runAction"), 1);
    let said = notices(&mut runtime);
    assert!(
        said.iter()
            .any(|one| one.0.starts_with("Tower: Could not reach GitHub")
                && one.0.ends_with("Pull request #44 may have been merged.")),
        "{said:?}"
    );
}

#[test]
fn trust_given_for_one_address_is_not_used_at_another() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path(), "spread-settings");
    trust_both(&mut runtime);
    // Paired again with the same id at another address, and saving that failed: the list keeps the
    // old address, and the screen talks to the new one.
    runtime
        .state
        .screen_of_mut(TOWER)
        .expect("the tower")
        .origin = "https://elsewhere.example.test".to_owned();
    open_pull(&mut runtime);
    let mut told = HashSet::new();
    drive(&mut runtime, &mut told);
    write_comment(&mut runtime);
    drive(&mut runtime, &mut told);
    assert_eq!(sent_to(&mut runtime, DESK, "pullRequests.comment"), 1);
    assert_eq!(calls(&mut runtime, TOWER), []);
}

#[test]
fn a_removed_machine_loses_its_trust_at_the_press() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path(), "spread-settings");
    trust_both(&mut runtime);
    let store = Store::new(folder.path().to_owned());
    assert_eq!(store.pull_sharing().len(), 2);
    runtime.update(move |app, tx| {
        app.remove_machine(TOWER, tx);
        // Before anything is heard of the removal: it must not depend on how that ends.
        let left = store.pull_sharing();
        assert!(
            left.iter().all(|one| one.environment_id != TOWER),
            "{left:?}"
        );
    });
}
