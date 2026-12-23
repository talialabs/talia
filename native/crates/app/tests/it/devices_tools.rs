//! The tools of a device: what is read, what each control sends, and what becomes of an answer.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::devices_tools_scenes::{answers, detail};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, enter, scene, settle};

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let called = |action: &Action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    };
    actions.iter().filter_map(called).collect()
}

/// What was last asked to be done to the device, without its name.
fn done(runtime: &Runtime<App>) -> Value {
    let (_, mut payload) = calls(runtime, "device.action").pop().expect("a call");
    let body = payload.as_object_mut().expect("an object");
    assert_eq!(body.remove("hostId"), Some(json!("local")));
    assert!(body.remove("deviceId").is_some());
    payload
}

fn answer(runtime: &mut Runtime<App>, method: &str, value: Value) {
    runtime.update(|app, _| answers(app.main_mut().expect("the main screen"), method, value));
    settle(runtime);
}

fn refuse(runtime: &mut Runtime<App>, refusal: Refusal) {
    let (number, _) = calls(runtime, "device.action").pop().expect("a call");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    });
    settle(runtime);
}

fn named(runtime: &Runtime<App>, name: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|element| element.accessible_name.as_deref() == Some(name))
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

#[test]
fn the_rail_turns_the_lights_and_the_text() {
    let mut runtime = scene("device");
    // Nothing is known of the device yet: nothing can be changed.
    press(&mut runtime, "device:appearance");
    press(&mut runtime, "device:text");
    press(&mut runtime, "device:rotate");
    assert!(calls(&runtime, "device.action").is_empty());
    let (_, asked) = calls(&runtime, "device.detail").pop().expect("a read");
    assert_eq!(
        asked,
        json!({"hostId": "local", "deviceId": "emulator-5554"})
    );
    answer(&mut runtime, "device.detail", detail());

    press(&mut runtime, "device:appearance");
    assert_eq!(
        done(&runtime),
        json!({"type": "setAppearance", "value": "dark"})
    );
    // One thing at a time.
    press(&mut runtime, "device:appearance");
    press(&mut runtime, "device:rotate");
    assert_eq!(calls(&runtime, "device.action").len(), 1);
    let mut dark = detail();
    dark["settings"]["appearance"] = json!("dark");
    answer(&mut runtime, "device.action", dark);
    assert!(named(&runtime, "Switch device to light mode"));

    press(&mut runtime, "device:text");
    press(&mut runtime, "device-text:large");
    assert_eq!(
        done(&runtime),
        json!({"type": "setTextSize", "value": "large"})
    );
    answer(&mut runtime, "device.action", detail());
    press(&mut runtime, "device:rotate");
    press(&mut runtime, "device-turn:Landscape");
    assert_eq!(
        done(&runtime),
        json!({"type": "setOrientation", "value": "landscape_left"})
    );
}

#[test]
fn the_panel_places_the_device_and_decides_rights() {
    let mut runtime = scene("device-tools");
    // Without a place typed there is nothing to set.
    press(&mut runtime, "device-locate");
    assert!(calls(&runtime, "device.action").is_empty());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.devices_tools.latitude = rune::TextEdit::new("59.5");
        main.devices_tools.longitude = rune::TextEdit::new("18");
    });
    settle(&mut runtime);
    press(&mut runtime, "device-locate");
    assert_eq!(
        done(&runtime),
        json!({"type": "setLocation", "latitude": 59.5, "longitude": 18.0})
    );
    answer(&mut runtime, "device.action", detail());
    // An emulator cannot forget its place, and cannot forget a right.
    assert!(runtime.find("device-unlocate").is_none());
    assert!(runtime.find("device-reset").is_none());

    // The app in front, when none is typed.
    press(&mut runtime, "device-grant");
    assert_eq!(
        done(&runtime),
        json!({"type": "setPermission", "appId": "dev.example.lighthouse",
               "permission": "camera", "decision": "grant"})
    );
    answer(&mut runtime, "device.action", detail());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.devices_tools.app = rune::TextEdit::new(" dev.other ");
        main.devices_tools.permission = "motion";
    });
    settle(&mut runtime);
    press(&mut runtime, "device-revoke");
    assert_eq!(
        done(&runtime),
        json!({"type": "setPermission", "appId": "dev.other",
               "permission": "motion", "decision": "revoke"})
    );
}

#[test]
fn an_iphone_can_forget_its_place_and_needs_an_app_named() {
    let mut runtime = scene("device-tools-phone");
    assert!(runtime.find("device-reset").is_some());
    // No app is in front and none is typed.
    press(&mut runtime, "device-grant");
    assert!(calls(&runtime, "device.action").is_empty());
    press(&mut runtime, "device-unlocate");
    assert_eq!(done(&runtime), json!({"type": "clearLocation"}));
    // An iPhone has no menu of ways to stand.
    assert!(runtime.find("device-orientation").is_none());
}

#[test]
fn a_refusal_is_said_and_a_lost_answer_is_not_called_a_failure() {
    let mut runtime = scene("device");
    answer(&mut runtime, "device.detail", detail());
    press(&mut runtime, "device:appearance");
    refuse(
        &mut runtime,
        Refusal {
            tag: "DeviceOperationError".to_owned(),
            text: "The emulator did not take it.".to_owned(),
        },
    );
    assert!(named(&runtime, "The emulator did not take it."));

    let reads = calls(&runtime, "device.detail").len();
    press(&mut runtime, "device:appearance");
    refuse(
        &mut runtime,
        Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection was lost.".to_owned(),
        },
    );
    assert!(named(&runtime, "No answer came; it may have been done."));
    // What the device says now is asked again.
    assert_eq!(calls(&runtime, "device.detail").len(), reads + 1);
}

#[test]
fn an_emulator_is_read_and_darkened_through_the_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().devices();
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.toggle_panel();
    });
    runtime.frame(FRAME);
    runtime.click("open:device");
    until(&mut runtime, "the emulator in the list", |runtime| {
        runtime.find("device-name:emulator-5554").is_some()
    });
    runtime.click("device-name:emulator-5554");
    until(&mut runtime, "what the emulator says", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.device_tools_disabled())
    });
    // The button is lit with the next frame.
    runtime.frame(FRAME);
    runtime.click("device:appearance");
    until(&mut runtime, "the dark", |runtime| {
        named(runtime, "Switch device to light mode")
    });
    let log = home.hub_log();
    assert!(
        log.contains("adb -s emulator-5554 shell cmd uimode night yes"),
        "{log}"
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_app_section_opens_launches_and_ends_apps() {
    let mut runtime = scene("device-tools");
    press(&mut runtime, "device-terminate");
    assert_eq!(
        done(&runtime),
        json!({"type": "terminateApp", "appId": "dev.example.lighthouse"})
    );
    answer(&mut runtime, "device.action", detail());
    press(&mut runtime, "device-relaunch");
    assert_eq!(
        done(&runtime),
        json!({"type": "launchApp", "appId": "dev.example.lighthouse"})
    );
    answer(&mut runtime, "device.action", detail());

    // Nothing typed, nothing sent.
    let before = calls(&runtime, "device.action").len();
    press(&mut runtime, "device-open-url");
    assert_eq!(calls(&runtime, "device.action").len(), before);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.devices_tools.url = rune::TextEdit::new("  lighthouse://tides ");
    });
    settle(&mut runtime);
    press(&mut runtime, "device-open-url");
    assert_eq!(
        done(&runtime),
        json!({"type": "openUrl", "url": "lighthouse://tides"})
    );
    // What was typed stays until it is done.
    let typed = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.devices_tools.url.text.clone()
    };
    assert!(!typed(&runtime).is_empty());
    answer(&mut runtime, "device.action", detail());
    assert!(typed(&runtime).is_empty());

    // Return sends too.
    runtime.click("device-launch-id");
    for key in "a.b".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(key.to_string())));
    }
    settle(&mut runtime);
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    assert_eq!(done(&runtime), json!({"type": "launchApp", "appId": "a.b"}));
}

#[test]
fn the_switches_show_what_the_device_says_and_change_it() {
    let mut runtime = scene("device-tools");
    press(&mut runtime, "device-switch:Network");
    assert_eq!(
        done(&runtime),
        json!({"type": "setToggle", "setting": "networkEnabled", "value": false})
    );
    assert!(runtime.find("device-switch:VoiceOver").is_none());

    let mut runtime = scene("device-tools-phone");
    press(&mut runtime, "device-glass:tinted");
    assert_eq!(
        done(&runtime),
        json!({"type": "setLiquidGlass", "value": "tinted"})
    );
    let mut said = detail();
    said["settings"] = json!({"reduceTransparency": true});
    answer(&mut runtime, "device.action", said);
    // What the device does not say cannot be switched.
    press(&mut runtime, "device-switch:VoiceOver");
    assert_eq!(calls(&runtime, "device.action").len(), 1);
    press(&mut runtime, "device-switch:Reduce Transparency");
    assert_eq!(
        done(&runtime),
        json!({"type": "setToggle", "setting": "reduceTransparency", "value": false})
    );
}

#[test]
fn a_push_goes_to_the_app_in_front() {
    let mut runtime = scene("device-tools-phone");
    assert!(named(&runtime, "Open an app first."));
    let mut said = detail();
    said["foregroundApp"] = json!({"id": "dev.example.lighthouse"});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.devices_tools.reading.detail =
            talia_native_client::devices::tools::Detail::read(&said);
        main.devices_tools.push = rune::TextEdit::new("Fog rising");
    });
    settle(&mut runtime);
    // It is the last part of the panel.
    let (x, y) = runtime.find("device-reset").expect("the rights");
    runtime.wheel(x, y, -2000.0);
    settle(&mut runtime);
    press(&mut runtime, "device-push");
    assert_eq!(
        done(&runtime),
        json!({"type": "sendPush", "appId": "dev.example.lighthouse", "payload": "Fog rising"})
    );
}
