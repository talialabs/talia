//! Settings, Devices: the switches and the hosts reached over SSH, on made-up data. No host is
//! ever reached: what the server would answer is given by the test.

use std::sync::atomic::{AtomicBool, Ordering};

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::scenes;
use talia_native_client::connection::State;
use talia_native_client::{Action, Call, Event, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, scene_timed, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn write(runtime: &mut Runtime<App>, key: &str, words: &str) {
    click(runtime, key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn said(runtime: &Runtime<App>) -> String {
    let words = (runtime.elements().into_iter()).flat_map(|element| {
        [element.text, element.accessible_name]
            .into_iter()
            .flatten()
    });
    words.collect::<Vec<_>>().join("\n")
}

fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                let Call { payload, .. } = call;
                Some((*number, payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let number = sent(runtime, method).last().expect("a call").0;
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn refused(text: &str) -> Result<Value, Refusal> {
    Err(Refusal {
        tag: "DeviceError".to_owned(),
        text: text.to_owned(),
    })
}

fn lost() -> Result<Value, Refusal> {
    Err(Refusal {
        tag: talia_native_client::NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    })
}

/// The title and the words of the newest message.
fn newest(runtime: &Runtime<App>) -> (String, String) {
    let said = main_of(runtime).notices_said();
    let (_, title, text) = said.first().expect("a message").clone();
    (title, text.unwrap_or_default())
}

fn settings(runtime: &Runtime<App>) -> Value {
    main_of(runtime).server_config().settings().clone()
}

#[test]
fn the_sources_say_how_they_stand_and_a_failed_one_is_tried_again() {
    let mut runtime = scene("settings-devices");
    let words = said(&runtime);
    for one in [
        "Attic Mac",
        "builder@attic.test",
        "Local simulators",
        "Can't connect. ssh: connect to host barn: No route to host",
        "Hub: v1.4.0",
        "agent-device: v0.9.0",
    ] {
        assert!(words.contains(one), "{one} in {words}");
    }
    click(&mut runtime, "device-retry-barn");
    let (_, payload) = sent(&runtime, "device.list").pop().expect("a retry");
    assert_eq!(payload, json!({"retryHostId": "barn"}));
    answer(&mut runtime, "device.list", refused("Still no route."));
    assert_eq!(
        newest(&runtime),
        ("Barn was not tried again".into(), "Still no route.".into())
    );

    click(&mut runtime, "agent-device-access-version");
    click(&mut runtime, "agent-update");
    let (_, payload) = sent(&runtime, "device.list").pop().expect("an update");
    assert_eq!(payload, json!({"updateTool": "agent"}));
    answer(&mut runtime, "device.list", lost());
    assert_eq!(
        newest(&runtime),
        (
            "Agent device: no answer".into(),
            "No answer came; it may have been done.".into()
        )
    );
    click(&mut runtime, "agent-check");
    let (_, payload) = sent(&runtime, "device.list").pop().expect("a look");
    assert_eq!(payload, json!({"inspectOnly": true}));
}

#[test]
fn a_switch_is_sent_to_the_device_service_and_a_refusal_names_it() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-hub-switch");
    let (_, payload) = sent(&runtime, "device.configure").pop().expect("sent");
    assert_eq!(
        payload,
        json!({"enabled": false, "agentAccessEnabled": false})
    );
    // While it waits, neither switch takes another press.
    click(&mut runtime, "agent-device-access-switch");
    assert_eq!(sent(&runtime, "device.configure").len(), 1);
    answer(
        &mut runtime,
        "device.configure",
        refused("The hub is busy."),
    );
    assert_eq!(
        newest(&runtime),
        (
            "Device hub was not turned off".into(),
            "The hub is busy.".into()
        )
    );
}

#[test]
fn a_session_that_may_not_and_a_managed_setting_send_nothing() {
    let mut runtime = scene("settings-devices");
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_change_devices(Some(false));
    settle(&mut runtime);
    assert!(said(&runtime).contains("This connection cannot change settings on harbour."));
    for key in [
        "device-hub-switch",
        "device-add",
        "device-edit-attic",
        "device-remove-attic",
        "device-test-attic",
    ] {
        click(&mut runtime, key);
    }
    for method in [
        "device.configure",
        "device.testHost",
        "server.updateSettings",
    ] {
        assert!(sent(&runtime, method).is_empty(), "{method}");
    }

    let mut runtime = scene("settings-devices");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] = json!({
        "organization": "Harbour Works",
        "lockedSettings": ["enableDeviceSupport", "deviceHosts"],
    });
    main.set_config(&config);
    settle(&mut runtime);
    assert!(said(&runtime).contains("Managed by Harbour Works."));
    for key in ["device-hub-switch", "device-add", "device-remove-attic"] {
        click(&mut runtime, key);
    }
    for method in ["device.configure", "server.updateSettings"] {
        assert!(sent(&runtime, method).is_empty(), "{method}");
    }
}

#[test]
fn a_host_is_checked_as_written_saved_and_removed() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-add");
    write(&mut runtime, "device-target", "me@cellar.test");
    click(&mut runtime, "device-check");
    let (_, host) = sent(&runtime, "device.testHost").pop().expect("a check");
    assert_eq!(host["target"], "me@cellar.test");
    assert_eq!(host["label"], "me@cellar.test");
    let found = json!({"kind": "ssh", "platforms": [{"platform": "ios", "available": true}]});
    answer(&mut runtime, "device.testHost", Ok(found));
    assert!(said(&runtime).contains("iOS available"));
    assert!(runtime.find("device-check-result").is_some());
    // Another target has not been checked.
    write(&mut runtime, "device-target", "2");
    assert!(runtime.find("device-check-result").is_none());

    // Without a name it is not saved.
    click(&mut runtime, "device-save");
    assert!(sent(&runtime, "server.updateSettings").is_empty());
    write(&mut runtime, "device-name", "Cellar");
    click(&mut runtime, "device-save");
    let (_, payload) = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("saved");
    let list = payload["patch"]["deviceHosts"].as_array().expect("hosts");
    assert_eq!(list.len(), 3);
    assert_eq!(list[2]["target"], "me@cellar.test2");
    assert_eq!(list[2]["label"], "Cellar");
    answer(&mut runtime, "server.updateSettings", refused("Read only."));
    assert_eq!(
        newest(&runtime),
        ("Cellar was not saved".into(), "Read only.".into())
    );
    // The dialog stays with what was written.
    assert!(runtime.find("device-save").is_some());
    click(&mut runtime, "device-save");
    let mut saved = settings(&runtime);
    saved["deviceHosts"] = payload["patch"]["deviceHosts"].clone();
    answer(&mut runtime, "server.updateSettings", Ok(saved));
    assert!(runtime.find("device-save").is_none());
    assert!(said(&runtime).contains("me@cellar.test2"));

    // Removing asks first, and can be taken back.
    let writes = sent(&runtime, "server.updateSettings").len();
    click(&mut runtime, "device-remove-attic");
    assert!(said(&runtime).contains("Remove Attic Mac?"));
    click(&mut runtime, "device-remove-no");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), writes);
    click(&mut runtime, "device-remove-attic");
    click(&mut runtime, "device-remove-yes");
    let (_, payload) = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("removed");
    let list = payload["patch"]["deviceHosts"].as_array().expect("hosts");
    let ids: Vec<&Value> = list.iter().map(|one| &one["label"]).collect();
    assert_eq!(ids, ["Barn", "Cellar"]);
}

#[test]
fn an_outcome_is_still_said_after_the_server_was_put_aside() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-remove-attic");
    click(&mut runtime, "device-remove-yes");
    let number = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("sent")
        .0;
    runtime.state.put_aside_scripted("env");
    settle(&mut runtime);
    let aside = runtime.state.scripted_aside("env").expect("put aside");
    let answer = lost();
    aside.heard(Event::Answered { number, answer });
    let said = aside.notices_said();
    let (_, title, words) = said.first().expect("a message");
    assert_eq!(title, "Attic Mac: no answer");
    assert_eq!(
        words.as_deref(),
        Some("No answer came; it may have been done.")
    );
}

#[test]
fn leaving_the_page_keeps_the_outcome_of_a_check() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-test-attic");
    assert!(said(&runtime).contains("Testing connection"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::About);
    settle(&mut runtime);
    answer(
        &mut runtime,
        "device.testHost",
        refused("Permission denied."),
    );
    assert_eq!(
        newest(&runtime),
        (
            "Attic Mac: connection check failed".into(),
            "Permission denied.".into()
        )
    );
}

#[test]
fn a_switch_is_worded_by_what_the_server_holds_afterwards() {
    let mut runtime = scene("settings-devices");
    let held = |runtime: &mut Runtime<App>, on: bool| {
        let main = runtime.state.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["enableDeviceSupport"] = on.into();
        main.set_config(&config);
        settle(runtime);
    };
    held(&mut runtime, false);
    click(&mut runtime, "device-hub-switch");
    let (_, payload) = sent(&runtime, "device.configure").pop().expect("sent");
    assert_eq!(
        payload,
        json!({"enabled": true, "onboardingCompleted": true})
    );
    // Saved, and then the tools could not be prepared.
    held(&mut runtime, true);
    answer(&mut runtime, "device.configure", refused("No space left."));
    assert_eq!(
        newest(&runtime),
        (
            "Device hub is on, but an error followed".into(),
            "No space left.".into()
        )
    );
    click(&mut runtime, "device-hub-switch");
    answer(&mut runtime, "device.configure", lost());
    assert_eq!(
        newest(&runtime),
        (
            "Device hub: no answer".into(),
            "No answer came; it may have been done.".into()
        )
    );
}

#[test]
fn after_a_reconnection_the_session_is_asked_again_and_the_page_says_so() {
    let mut runtime = scene("settings-devices");
    let show = |runtime: &mut Runtime<App>, connection: State| {
        let main = runtime.state.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
        settle(runtime);
    };
    let connected = main_of(&runtime).view.connection.clone();
    let waiting = State::Waiting {
        failures: 1,
        reason: "gone".to_owned(),
    };
    show(&mut runtime, waiting);
    show(&mut runtime, connected);
    assert!(said(&runtime).contains("Checking what this connection may change on harbour."));
    click(&mut runtime, "device-hub-switch");
    assert!(sent(&runtime, "device.configure").is_empty());
}

#[test]
fn a_question_about_rights_without_an_answer_is_asked_again_after_a_moment() {
    static LATER: AtomicBool = AtomicBool::new(false);
    fn clock() -> i64 {
        scenes::NOW
            + if LATER.load(Ordering::Relaxed) {
                4000
            } else {
                0
            }
    }
    let mut runtime = scene_timed("settings-devices", clock);
    let asked = |runtime: &Runtime<App>| {
        let fetched = actions(runtime).iter().filter_map(|action| match action {
            Action::Fetch { number, .. } => Some(*number),
            _ => None,
        });
        fetched.collect::<Vec<_>>()
    };
    let show = |runtime: &mut Runtime<App>, connection: State| {
        let main = runtime.state.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
        settle(runtime);
    };
    let connected = main_of(&runtime).view.connection.clone();
    let waiting = State::Waiting {
        failures: 1,
        reason: "gone".to_owned(),
    };
    show(&mut runtime, waiting);
    show(&mut runtime, connected);
    let number = *asked(&runtime).last().expect("asked");
    let before = asked(&runtime).len();
    let main = runtime.state.main_mut().expect("the main screen");
    let file = Err(Refusal {
        tag: "Failed".to_owned(),
        text: "Not now.".to_owned(),
    });
    main.heard(Event::Fetched { number, file });
    settle(&mut runtime);
    assert_eq!(asked(&runtime).len(), before);
    LATER.store(true, Ordering::Relaxed);
    settle(&mut runtime);
    assert_eq!(asked(&runtime).len(), before + 1);
}
