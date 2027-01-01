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
        // The one that every one of these methods has.
        tag: "EnvironmentAuthorizationError".to_owned(),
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
fn the_ssh_options_fold_out_behind_a_button_with_their_name() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-add");
    let options = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("device-options"))
        .expect("the button");
    assert_eq!(options.role, "button");
    assert!(options.focusable);
    assert_eq!(options.accessible_name.as_deref(), Some("SSH options"));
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
    let refusal = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: "Read only.".to_owned(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refusal));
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
    crate::threads::wait_out_a_double_click(&mut runtime);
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
    crate::threads::wait_out_a_double_click(&mut runtime);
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
        reason: "gone".into(),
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
        reason: "gone".into(),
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

const KEY: &str = "made-up-key-7301";
/// What the server sends for a saved key.
const SAVED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// Neither what the window says nor its messages have the typed key.
fn unshown(runtime: &Runtime<App>) {
    assert!(!said(runtime).contains(KEY), "{}", said(runtime));
    let messages = format!("{:?}", main_of(runtime).notices_said());
    assert!(!messages.contains(KEY), "{messages}");
}

/// The settings as they are, with `patch` saved.
fn with(runtime: &Runtime<App>, patch: &Value) -> Value {
    let mut saved = settings(runtime);
    for (key, value) in patch["patch"].as_object().expect("a patch") {
        saved[key] = value.clone();
    }
    saved
}

#[test]
fn an_expo_key_is_checked_saved_once_and_never_shown() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-add-eas");
    write(&mut runtime, "device-key", KEY);
    unshown(&runtime);
    click(&mut runtime, "device-key-check");
    let (_, payload) = sent(&runtime, "device.easAccount").pop().expect("a check");
    assert_eq!(payload, json!({"accessToken": KEY}));
    let echo = format!("Expo does not know {KEY}.");
    answer(&mut runtime, "device.easAccount", refused(&echo));
    assert!(said(&runtime).contains("The key was refused."));
    unshown(&runtime);
    click(&mut runtime, "device-key-check");
    let account = json!({"signedInAs": "harbour", "credentialSource": "settings",
                         "apps": [{"id": "app-1", "fullName": "@harbour/tide"}]});
    answer(&mut runtime, "device.easAccount", Ok(account));
    assert!(said(&runtime).contains("Signed in as harbour with the access token saved here."));

    click(&mut runtime, "device-cloud-save");
    let (_, payload) = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("saved");
    let list = &payload["patch"]["easDeviceHosts"];
    assert_eq!(list.as_array().map(Vec::len), Some(2));
    // The saved key of the other host goes back as it came.
    assert_eq!(list[0]["accessToken"], SAVED);
    assert_eq!(list[1]["accessToken"], KEY);
    let echo = format!("No room for {KEY}.");
    answer(&mut runtime, "server.updateSettings", refused(&echo));
    assert_eq!(newest(&runtime).0, "Expo Simulators was not saved");
    unshown(&runtime);
    // The dialog stays with what was typed, so that it can be tried again.
    let editor = main_of(&runtime).cloud_editor().expect("the dialog");
    assert_eq!(editor.key.text, KEY);
    click(&mut runtime, "device-cloud-save");
    let mut saved = with(&runtime, &payload);
    saved["easDeviceHosts"][1]["accessToken"] = SAVED.into();
    answer(&mut runtime, "server.updateSettings", Ok(saved));
    assert!(main_of(&runtime).cloud_editor().is_none());
    unshown(&runtime);
}

#[test]
fn a_saved_key_stays_on_the_server_until_it_is_cleared() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-edit-pool");
    click(&mut runtime, "device-key-check");
    let (_, payload) = sent(&runtime, "device.simlockIdentity")
        .pop()
        .expect("a check");
    assert_eq!(
        payload,
        json!({"gatewayUrl": "https://gateway.example.test:4700", "hostId": "pool"})
    );
    answer(&mut runtime, "device.simlockIdentity", lost());
    assert!(said(&runtime).contains("No answer came."));
    click(&mut runtime, "device-cloud-save");
    let (_, payload) = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("saved");
    assert_eq!(
        payload["patch"]["simlockDeviceHosts"][0]["agentToken"],
        SAVED
    );
    answer(&mut runtime, "server.updateSettings", lost());
    assert_eq!(newest(&runtime).0, "Shared pool: no answer");

    click(&mut runtime, "device-key-clear");
    click(&mut runtime, "device-cloud-save");
    let (_, payload) = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("saved");
    assert_eq!(payload["patch"]["simlockDeviceHosts"][0]["agentToken"], "");
    let saved = with(&runtime, &payload);
    answer(&mut runtime, "server.updateSettings", Ok(saved));

    // Removing asks first.
    let writes = sent(&runtime, "server.updateSettings").len();
    click(&mut runtime, "device-remove-cloud");
    assert!(said(&runtime).contains("Remove Cloud phones?"));
    click(&mut runtime, "device-remove-no");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), writes);
    click(&mut runtime, "device-remove-cloud");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "device-remove-yes");
    let (_, payload) = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("removed");
    assert_eq!(payload["patch"], json!({"easDeviceHosts": []}));
}

#[test]
fn without_the_right_or_against_the_policy_no_key_goes_out() {
    let keys = [
        "device-add-eas",
        "device-add-simlock",
        "device-edit-cloud",
        "device-edit-pool",
        "device-remove-cloud",
        "device-remove-pool",
    ];
    for locked in [false, true] {
        let mut runtime = scene("settings-devices");
        let main = runtime.state.main_mut().expect("the main screen");
        if locked {
            let mut config = main.server_config().value().clone();
            config["managedPolicy"] = json!({
                "organization": "Harbour Works",
                "lockedSettings": ["easDeviceHosts", "simlockDeviceHosts"],
            });
            main.set_config(&config);
        } else {
            main.may_change_devices(Some(false));
        }
        settle(&mut runtime);
        for key in keys {
            click(&mut runtime, key);
            assert!(main_of(&runtime).cloud_editor().is_none(), "{key}");
            assert!(runtime.find("device-remove-yes").is_none(), "{key}");
        }
    }
    // The right is taken away while the dialog is open.
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-add-eas");
    write(&mut runtime, "device-key", KEY);
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_change_devices(Some(false));
    settle(&mut runtime);
    click(&mut runtime, "device-key-check");
    click(&mut runtime, "device-cloud-save");
    assert!(sent(&runtime, "device.easAccount").is_empty());
    assert!(sent(&runtime, "server.updateSettings").is_empty());
}

#[test]
fn a_typed_key_goes_with_the_page_and_with_the_server() {
    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-add-eas");
    write(&mut runtime, "device-key", KEY);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::About);
    settle(&mut runtime);
    assert!(main_of(&runtime).cloud_editor().is_none());

    let mut runtime = scene("settings-devices");
    click(&mut runtime, "device-add-eas");
    write(&mut runtime, "device-key", KEY);
    click(&mut runtime, "device-cloud-save");
    let number = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("sent")
        .0;
    runtime.state.put_aside_scripted("env");
    settle(&mut runtime);
    let aside = runtime.state.scripted_aside("env").expect("put aside");
    assert!(aside.cloud_editor().is_none());
    let text = format!("Not with {KEY}.");
    aside.heard(Event::Answered {
        number,
        answer: refused(&text),
    });
    let said = format!("{:?}", aside.notices_said());
    assert!(said.contains("Expo Simulators was not saved"), "{said}");
    assert!(!said.contains(KEY), "{said}");
}

#[test]
fn a_key_from_a_secret_provider_is_sent_as_its_reference() {
    let mut runtime = scene("settings-devices");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["featureFlags"] = json!({"secretProviders": true});
    config["secretReferences"] = json!(true);
    config["settings"]["secretProviders"] = json!({"team": {"kind": "one_password",
        "label": "Team vault", "config": {"account": "lighthouse"}}});
    main.set_config(&config);
    settle(&mut runtime);
    click(&mut runtime, "device-add-eas");
    write(&mut runtime, "device-key", KEY);
    click(&mut runtime, "device-key-source-trigger");
    let mut all = runtime.elements().into_iter();
    let option = all
        .find(|one| one.role == "option" && one.accessible_name.as_deref() == Some("Team vault"));
    click(&mut runtime, &option.expect("the provider").path);
    // What was typed does not stay behind the other field.
    let editor = main_of(&runtime).cloud_editor().expect("the dialog");
    assert!(editor.key.text.is_empty());
    // Without a path it is not saved.
    click(&mut runtime, "device-cloud-save");
    assert!(sent(&runtime, "server.updateSettings").is_empty());
    write(
        &mut runtime,
        "device-key-reference",
        "op://Lighthouse/Expo/token",
    );
    click(&mut runtime, "device-cloud-save");
    let (_, payload) = sent(&runtime, "server.updateSettings")
        .pop()
        .expect("saved");
    assert_eq!(
        payload["patch"]["easDeviceHosts"][1]["accessToken"],
        json!({"provider": "team", "reference": "op://Lighthouse/Expo/token"})
    );
}

#[test]
fn a_saved_token_is_not_taken_to_another_gateway() {
    for reference in [false, true] {
        let mut runtime = scene("settings-devices");
        let held = if reference {
            json!({"provider": "team", "reference": "op://Lighthouse/Pool/token"})
        } else {
            SAVED.into()
        };
        let main = runtime.state.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["settings"]["simlockDeviceHosts"][0]["agentToken"] = held.clone();
        main.set_config(&config);
        settle(&mut runtime);
        click(&mut runtime, "device-edit-pool");
        assert!(!said(&runtime).contains("Saving removes it"));
        // One more digit of the port: another gateway.
        write(&mut runtime, "device-url", "1");
        assert!(said(&runtime).contains("The saved token is for another gateway."));
        assert!(!said(&runtime).contains("Type to replace it."));
        click(&mut runtime, "device-key-check");
        let (_, payload) = sent(&runtime, "device.simlockIdentity")
            .pop()
            .expect("a check");
        assert_eq!(
            payload,
            json!({"gatewayUrl": "https://gateway.example.test:47001", "hostId": "pool"})
        );
        click(&mut runtime, "device-cloud-save");
        let (_, payload) = sent(&runtime, "server.updateSettings")
            .pop()
            .expect("saved");
        assert_eq!(
            payload["patch"]["simlockDeviceHosts"][0]["agentToken"],
            held
        );
    }
}

/// In a narrow window every button stays on the page, and none lies over the words of its source.
#[test]
fn the_buttons_of_a_narrow_window_stay_on_the_page() {
    for width in [700.0, 1360.0] {
        let runtime = crate::scene_in("settings-devices", (width, 1100.0), || scenes::NOW);
        let all = runtime.elements();
        let drawn: Vec<_> = all.iter().filter(|one| !one.exiting).collect();
        let keyed = |start: &str| {
            let start = start.to_owned();
            (drawn.iter()).filter(move |one| {
                one.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with(&start))
            })
        };
        let [left, _, wide, _] = keyed("devices-page").next().expect("the page").rect;
        assert!(
            keyed("device-add").count() > 1,
            "the offers to add a source"
        );
        for one in keyed("device-") {
            let [x, _, w, _] = one.rect;
            assert!(
                x >= left - 0.5 && x + w <= left + wide + 0.5,
                "{:?} {:?} leaves the page at {width}",
                one.key,
                one.rect
            );
        }
        let mut with_controls = 0;
        for row in keyed("device-source-") {
            let inside = format!("{}/", row.path);
            let parts = || drawn.iter().filter(|one| one.path.starts_with(&inside));
            let Some(controls) = parts().find(|one| one.key.as_deref() == Some("controls")) else {
                continue;
            };
            with_controls += 1;
            let [x, y, w, h] = controls.rect;
            let buttons = format!("{}/", controls.path);
            for words in parts().filter(|one| one.text.is_some()) {
                if words.path.starts_with(&buttons) {
                    continue;
                }
                let [a, b, c, d] = words.rect;
                assert!(
                    a + c <= x + 0.5 || x + w <= a + 0.5 || b + d <= y + 0.5 || y + h <= b + 0.5,
                    "the buttons {:?} lie over {:?} {:?} at {width}",
                    controls.rect,
                    words.text,
                    words.rect
                );
            }
        }
        assert!(with_controls > 1, "no source with buttons at {width}");
    }
}
