//! Devices in the panel: what the list and one device's buttons send, what appears by itself, and one
//! emulator of a scripted machine behind the real server.

use std::time::{Duration, Instant};

use rune::{Env, Ime, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::devices::FLOAT_OVER;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, Server};
use talia_native::devices_scenes::{beside, says, seen, state};
use talia_native::{SIZE, host_with};
use talia_native_client::browser::stream::Seen;
use talia_native_client::devices::hub::Follow;
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, settle};

fn actions(runtime: &Runtime<App>) -> &[Action] {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
}

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let called = |action: &Action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(called).collect()
}

fn answer(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let (number, _) = calls(runtime, method).pop().expect("a call");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    });
    settle(runtime);
}

/// What was said to the device's screen.
fn told(runtime: &Runtime<App>) -> Vec<String> {
    let message = |action: &Action| match action {
        Action::Tell { message, .. } => Some(message.to_string()),
        _ => None,
    };
    actions(runtime).iter().filter_map(message).collect()
}

fn server_says(runtime: &mut Runtime<App>, snapshot: Value) {
    runtime.update(|app, _| says(app.main_mut().expect("the main screen"), snapshot));
    settle(runtime);
}

fn screen_says(runtime: &mut Runtime<App>, what: Seen) {
    runtime.update(|app, _| seen(app.main_mut().expect("the main screen"), what));
    settle(runtime);
}

fn thread(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    main.thread_id().expect("an open thread").to_owned()
}

fn named(runtime: &Runtime<App>, name: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|element| element.accessible_name.as_deref() == Some(name))
}

fn watched(runtime: &Runtime<App>) -> Vec<String> {
    let screen = |action: &Action| match action {
        Action::Screen { screen, .. } => Some(screen.input.clone()),
        _ => None,
    };
    actions(runtime).iter().filter_map(screen).collect()
}

#[test]
fn the_list_starts_a_device_and_shows_it_in_a_tab_of_its_own() {
    let mut runtime = scene("devices");
    assert!(named(&runtime, "Open Pixel 9"));
    assert!(named(&runtime, "Boot Lighthouse Tablet"));
    assert!(named(
        &runtime,
        "The Android SDK and Emulator are available."
    ));
    let thread = thread(&runtime);

    runtime.click("device-boot:Tablet");
    settle(&mut runtime);
    let (_, payload) = calls(&runtime, "device.open").pop().expect("a call");
    assert_eq!(
        payload,
        json!({"threadId": thread, "hostId": "local", "deviceId": "Tablet", "platform": "android"})
    );
    // One at a time: the list makes way while the device starts.
    assert!(named(&runtime, "Starting device…"));
    assert!(named(&runtime, "Step 1 of 2: open device"));
    assert!(runtime.find("device-boot:small").is_none());

    // Booting gives it another id, which the server says first.
    let mut snapshot = state(&thread, &[]);
    snapshot["devices"][1]["id"] = json!("emulator-5556");
    snapshot["devices"][1]["booted"] = json!(true);
    snapshot["sessions"] = json!([{"threadId": thread, "hostId": "local",
        "deviceId": "emulator-5556", "openedAs": "Tablet", "platform": "android",
        "openedAt": "2026-12-22T10:00:01.000Z"}]);
    server_says(&mut runtime, snapshot);
    // The reply shows it, not the snapshot.
    assert!(beside::tab(&runtime, "device:local:emulator-5556").is_none());
    answer(
        &mut runtime,
        "device.open",
        json!({"threadId": thread, "hostId": "local", "deviceId": "emulator-5556"}),
    );
    assert!(beside::tab(&runtime, "device:local:emulator-5556").is_some());
    assert!(
        beside::tab(&runtime, "device").is_none(),
        "the list became it"
    );
    assert_eq!(
        watched(&runtime),
        ["/api/device-hub/vendor/serve-emu/ws?device=emulator-5556&frame-meta=1&hostId=local"]
    );
}

#[test]
fn a_running_device_is_stopped_from_the_list() {
    let mut runtime = scene("devices");
    runtime.click("device-stop:emulator-5554");
    let (_, payload) = calls(&runtime, "device.shutdown").pop().expect("a call");
    assert_eq!(
        payload,
        json!({"hostId": "local", "deviceId": "emulator-5554", "platform": "android"})
    );
    settle(&mut runtime);
    // Not twice.
    runtime.click("device-stop:emulator-5554");
    assert_eq!(calls(&runtime, "device.shutdown").len(), 1);
}

#[test]
fn the_setup_goes_step_by_step() {
    let mut runtime = scene("devices-setup");
    assert!(named(&runtime, "Enable device hub"));
    runtime.click("device-next");
    assert!(named(&runtime, "Enable device hub"), "not ready yet");
    runtime.click("device-switch:Enable device hub");
    let (_, payload) = calls(&runtime, "device.configure").pop().expect("a call");
    assert_eq!(payload, json!({"enabled": true}));

    let thread = thread(&runtime);
    let mut snapshot = state(&thread, &[]);
    snapshot["onboardingCompleted"] = json!(false);
    server_says(&mut runtime, snapshot);
    answer(&mut runtime, "device.configure", json!({}));
    runtime.click("device-next");
    settle(&mut runtime);
    assert!(named(
        &runtime,
        "iOS: iOS Simulators need a Mac with Xcode."
    ));
    assert!(named(&runtime, "Android: The Android SDK is available."));
    runtime.click("device-next");
    settle(&mut runtime);
    runtime.click("device-switch:Allow agents to control devices");
    let (_, payload) = calls(&runtime, "device.configure").pop().expect("a call");
    assert_eq!(payload, json!({"agentAccessEnabled": false}));
    answer(&mut runtime, "device.configure", json!({}));
    runtime.click("device-next");
    let (_, payload) = calls(&runtime, "device.configure").pop().expect("a call");
    assert_eq!(payload, json!({"onboardingCompleted": true}));
}

#[test]
fn a_machine_without_tools_says_what_is_missing() {
    let runtime = scene("devices-none");
    assert!(named(&runtime, "No devices found"));
    assert!(named(
        &runtime,
        "No simulator or emulator tools are available on this host."
    ));
    assert!(runtime.find("device-refresh").is_some());
}

#[test]
fn the_screen_and_the_buttons_speak_to_the_device() {
    let mut runtime = scene("device");
    assert!(named(&runtime, "Android Emulator screen"));
    runtime.click("device:home");
    runtime.click("device:back");
    runtime.click("device:recents");
    assert_eq!(
        told(&runtime),
        [
            r#"{"type":"home"}"#,
            r#"{"type":"back"}"#,
            r#"{"type":"recents"}"#
        ]
    );

    // A press in the middle is a finger down and up there.
    let before = told(&runtime).len();
    runtime.click("device-screen");
    let touches: Vec<Value> = (told(&runtime)[before..].iter())
        .map(|message| serde_json::from_str(message).expect("JSON"))
        .collect();
    assert_eq!(touches.len(), 2, "{touches:?}");
    assert_eq!(touches[0]["action"], "down");
    assert_eq!(touches[1]["action"], "up");
    for side in ["x", "y"] {
        let at = touches[0][side].as_f64().expect("a number");
        assert!((at - 0.5).abs() < 0.01, "{side} {at}");
    }

    // The screen has the keyboard now. A named key goes also with Control held.
    settle(&mut runtime);
    let before = told(&runtime).len();
    let mut left = KeyEvent::from(Key::Left);
    // Off macOS Rune reports Control as `cmd` too. On a Mac `cmd` is ⌘, which stays with the app.
    (left.mods.ctrl, left.mods.cmd) = (true, !cfg!(target_os = "macos"));
    runtime.key(left);
    runtime.key(KeyEvent::from(Key::Text("a".into())));
    settle(&mut runtime);
    assert_eq!(
        told(&runtime)[before..],
        [
            r#"{"type":"key","keycode":21}"#,
            r#"{"type":"text","text":"a"}"#
        ]
    );

    // A swipe upwards.
    let (x, y) = runtime.find("device-screen").expect("the screen");
    settle(&mut runtime);
    let before = told(&runtime).len();
    runtime.pointer_down(x, y + 100.0);
    runtime.frame(FRAME);
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.pointer_move(x, y - 100.0);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y - 100.0);
    settle(&mut runtime);
    let swipe: Vec<Value> = (told(&runtime)[before..].iter())
        .map(|message| serde_json::from_str(message).expect("JSON"))
        .collect();
    let actions: Vec<&str> = swipe
        .iter()
        .filter_map(|one| one["action"].as_str())
        .collect();
    assert_eq!(actions, ["down", "move", "move", "up"]);
    let height = |one: &Value| one["y"].as_f64().expect("a number");
    assert!(height(&swipe[0]) > height(&swipe[3]), "{swipe:?}");

    // The screen has the keyboard now. A key is taken with the next frame.
    let before = told(&runtime).len();
    runtime.key(KeyEvent::from(Key::Text("a".to_owned())));
    runtime.key(KeyEvent::from(Key::Backspace));
    settle(&mut runtime);
    assert_eq!(
        told(&runtime)[before..],
        [
            r#"{"type":"text","text":"a"}"#,
            r#"{"type":"key","keycode":67}"#
        ]
    );

    // Behind other windows no screenshots are asked for.
    for (viewing, message) in [(false, "\0away"), (true, "\0back")] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.set_viewing(viewing);
        });
        assert_eq!(told(&runtime).pop().as_deref(), Some(message));
    }

    // While the socket is gone nothing is sent, and the panel says so.
    screen_says(
        &mut runtime,
        Seen::Said(json!({"type": "input", "connected": false, "detail": "closed 1011"})),
    );
    assert!(named(
        &runtime,
        "Input disconnected (closed 1011), reconnecting…"
    ));
    let before = told(&runtime).len();
    runtime.click("device:home");
    runtime.click("device-screen");
    assert_eq!(told(&runtime).len(), before);
}

#[test]
fn what_an_input_method_composes_is_typed_on_an_emulator() {
    let mut runtime = scene("device");
    let before = told(&runtime).len();
    // Nothing is taken while the screen has no keyboard.
    runtime.ime(Ime::Commit("é".to_owned()));
    settle(&mut runtime);
    assert_eq!(told(&runtime).len(), before);

    runtime.click("device-screen");
    settle(&mut runtime);
    let before = told(&runtime).len();
    runtime.ime(Ime::Preedit("ni".to_owned(), None, Vec::new()));
    settle(&mut runtime);
    assert!(named(&runtime, "Composing: ni"));
    assert_eq!(told(&runtime).len(), before);
    runtime.ime(Ime::Commit("你好".to_owned()));
    settle(&mut runtime);
    assert!(!named(&runtime, "Composing: ni"));
    assert_eq!(
        told(&runtime)[before..],
        [r#"{"type":"text","text":"你好"}"#]
    );
}

/// The number of the last read or change of the hinge, and its path and body.
fn hinge_asked(runtime: &Runtime<App>) -> Option<(u64, Follow)> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::DeviceHub { number, follow } => Some((*number, follow.clone())),
            _ => None,
        })
}

fn hub_says(runtime: &mut Runtime<App>, number: u64, value: Value) {
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").heard(Event::Seen {
            number,
            seen: Seen::Said(value),
        });
    });
    settle(runtime);
}

#[test]
fn an_android_foldable_is_folded_and_unfolded() {
    let mut runtime = scene("device");
    let (number, follow) = hinge_asked(&runtime).expect("the hinge is read");
    assert!(matches!(&follow, Follow::Read(path) if path.contains("/api/fold?device=")));
    assert!(
        runtime.find("device:fold").is_none(),
        "nothing until it says"
    );
    let fold = |posture: &str| {
        json!({"ok": true,
            "fold": {"supported": true, "posture": posture, "hingeAngle": 180}})
    };
    hub_says(&mut runtime, number, fold("opened"));
    runtime.click("device:fold");
    settle(&mut runtime);
    let (number, follow) = hinge_asked(&runtime).expect("a change");
    assert!(matches!(&follow, Follow::Post(_, body) if body == r#"{"posture":"closed"}"#));
    // Nothing more while it is under way.
    runtime.click("device:unfold");
    settle(&mut runtime);
    assert_eq!(hinge_asked(&runtime).expect("the same").0, number);

    hub_says(
        &mut runtime,
        number,
        json!({"error": "The hinge is stuck."}),
    );
    assert!(named(&runtime, "The hinge is stuck."));
    let (number, follow) = hinge_asked(&runtime).expect("it is looked at");
    assert!(matches!(follow, Follow::Read(_)));
    hub_says(&mut runtime, number, fold("closed"));
    runtime.click("device:unfold");
    settle(&mut runtime);
    let (_, follow) = hinge_asked(&runtime).expect("a change");
    assert!(matches!(&follow, Follow::Post(_, body) if body == r#"{"posture":"opened"}"#));
}

#[test]
fn a_duo_is_folded_and_stood_one_command_at_a_time() {
    let mut runtime = scene("device");
    assert!(runtime.find("device:duo-closed").is_none());
    let screen = |orientation: &str, pose: Value| {
        json!({"type": "screen", "width": 900, "height": 1200, "orientation": orientation,
            "screenId": 3, "supportsHingeAngle": true, "hingeAngle": 180, "hingePose": pose})
    };
    screen_says(
        &mut runtime,
        Seen::Said(screen("landscape_left", Value::Null)),
    );
    let before = told(&runtime).len();
    runtime.click("device:duo-closed");
    settle(&mut runtime);
    runtime.click("device:duo-half");
    settle(&mut runtime);
    let sent = told(&runtime)[before..].to_vec();
    assert_eq!(sent.len(), 1, "one waits: {sent:?}");
    let first: Value = serde_json::from_str(&sent[0][1..]).expect("JSON");
    assert_eq!(first["command"], json!({"control": "angle", "value": 0}));
    screen_says(
        &mut runtime,
        Seen::Said(json!({"type": "duo", "requestId": first["requestId"], "ok": true})),
    );
    let next = told(&runtime).pop().expect("the waiting one");
    assert!(next.contains(r#""value":90"#), "{next}");

    // On a stand, a fold first holds it as it was before: upright, on the inner screen.
    let reply: Value = serde_json::from_str(&next[1..]).expect("JSON");
    screen_says(
        &mut runtime,
        Seen::Said(json!({"type": "duo", "requestId": reply["requestId"], "ok": true})),
    );
    runtime.click("device:duo-tent");
    settle(&mut runtime);
    let tent = told(&runtime).pop().expect("sent");
    assert!(tent.contains(r#""value":"tent""#), "{tent}");
    let tent: Value = serde_json::from_str(&tent[1..]).expect("JSON");
    screen_says(
        &mut runtime,
        Seen::Said(json!({"type": "duo", "requestId": tent["requestId"], "ok": true})),
    );
    screen_says(&mut runtime, Seen::Said(screen("portrait", json!("tent"))));
    let before = told(&runtime).len();
    runtime.click("device:duo-open");
    settle(&mut runtime);
    assert_eq!(
        told(&runtime)[before..],
        ["\u{7}{\"orientation\":\"landscape_left\"}"]
    );
    // The screen that follows a turn answers it.
    screen_says(
        &mut runtime,
        Seen::Said(screen("landscape_left", json!("tent"))),
    );
    let open = told(&runtime).pop().expect("then the fold");
    assert!(open.contains(r#""value":180"#), "{open}");
}

#[test]
fn a_screenshot_is_asked_for_and_its_place_is_said() {
    let mut runtime = scene("device");
    let folder = tempfile::tempdir().expect("a folder");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.devices.downloads = Some(folder.path().to_owned());
    });
    runtime.click("device:screenshot");
    let asked = told(&runtime).pop().expect("a message");
    let file = asked.strip_prefix("\0save:").expect("a screenshot");
    assert!(
        file.starts_with(&folder.path().display().to_string()),
        "{file}"
    );
    assert!(
        file.contains("Pixel-9-") && file.ends_with(".png"),
        "{file}"
    );
    screen_says(
        &mut runtime,
        Seen::Said(json!({"type": "saved", "file": file})),
    );
    assert!(named(&runtime, "Screenshot saved"));
}

#[test]
fn powering_off_closes_the_tab_and_another_tab_stops_watching() {
    let mut runtime = scene("device");
    runtime.click("device:more");
    settle(&mut runtime);
    runtime.click("device-power-off");
    let (_, payload) = calls(&runtime, "device.close").pop().expect("a call");
    assert_eq!(payload["shutdown"], true);
    assert_eq!(payload["deviceId"], "emulator-5554");
    answer(&mut runtime, "device.close", json!(null));
    assert!(beside::tab(&runtime, "device:local:emulator-5554").is_none());
    let unwatched = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unwatch { .. }));
    assert!(unwatched);
}

#[test]
fn a_device_that_an_agent_opens_appears_and_a_closed_tab_stays_closed() {
    let mut runtime = scene("devices");
    let thread = thread(&runtime);
    server_says(&mut runtime, state(&thread, &["emulator-5554"]));
    assert!(beside::tab(&runtime, "device:local:emulator-5554").is_some());
    assert_eq!(watched(&runtime).len(), 1);

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface("device:local:emulator-5554");
    });
    settle(&mut runtime);
    server_says(&mut runtime, state(&thread, &[]));
    let mut again = state(&thread, &["emulator-5554"]);
    again["sessions"][0]["openedAt"] = json!("2026-12-22T11:00:00.000Z");
    server_says(&mut runtime, again);
    assert!(beside::tab(&runtime, "device:local:emulator-5554").is_none());

    // Of another thread: its own panel has it, this one does not change.
    let other = state("another-thread", &["emulator-5554"]);
    server_says(&mut runtime, other);
    let main = runtime.state.main().expect("the main screen");
    assert!(!matches!(main.surface(), Some(Surface::Device(Some(_)))));
}

/// A real server with a scripted emulator, its list, and the emulator opened from it.
fn opened(home: &Home, tokio: &tokio::runtime::Runtime) -> (Talia, Runtime<App>) {
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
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
    beside::new_tab(&mut runtime);
    runtime.click("open:m");
    until(&mut runtime, "the emulator in the list", |runtime| {
        runtime.find("device-name:emulator-5554").is_some()
    });
    runtime.click("device-name:emulator-5554");
    (server, runtime)
}

/// The screen's picture has this size and input is taken.
fn shows(runtime: &Runtime<App>, size: (u32, u32)) -> bool {
    let main = runtime.state.main();
    let live = main.and_then(|main| main.device.live.as_ref());
    live.is_some_and(|live| live.size == Some(size) && live.input)
}

/// Runs for half a second, and then until `done`, and says how many frames after the half second
/// showed something new.
fn draws(runtime: &mut Runtime<App>, done: impl Fn(Duration) -> bool) -> u32 {
    let settled = Instant::now();
    while settled.elapsed() < Duration::from_millis(500) {
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
    let (start, mut drawn) = (Instant::now(), 0);
    while !done(start.elapsed()) {
        assert!(start.elapsed() < talia_native_testing::PATIENCE, "not done");
        drawn += u32::from(runtime.step_headless(FRAME));
        std::thread::sleep(Duration::from_millis(5));
    }
    drawn
}

#[test]
fn a_video_that_cannot_be_read_gives_way_to_a_picture_a_second() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().devices();
    // A parameter set and the start of a picture, then noise.
    let mut damaged = vec![
        0, 0, 0, 1, 9, 0x10, 0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1e, 0xff,
    ];
    damaged.extend([0, 0, 0, 1, 0x68, 0xff, 0xff, 0, 0, 0, 1, 0x65]);
    damaged.extend((0..600u32).map(|at| u8::try_from(at * 97 % 251).unwrap_or(1) | 1));
    home.video(&damaged);
    let (server, mut runtime) = opened(&home, &tokio);
    until(&mut runtime, "the line that says why", |runtime| {
        named(
            runtime,
            "One picture a second: the video could not be read.",
        )
    });
    until(&mut runtime, "a screenshot and input", |runtime| {
        shows(runtime, (90, 200))
    });
    let shots = || home.hub_log().matches("/api/screenshot").count();
    let before = shots();
    let drawn = draws(&mut runtime, |_| shots() >= before + 2);
    assert_eq!(drawn, 0, "an unchanged screen draws");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn an_emulator_is_listed_seen_and_pressed_through_the_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().devices();
    let (server, mut runtime) = opened(&home, &tokio);
    // The video's size: the screenshots' is another.
    until(&mut runtime, "the video and input", |runtime| {
        shows(runtime, (96, 200))
    });
    assert!(beside::tab(&runtime, "device:local:emulator-5554").is_some());
    assert!(runtime.find("device-reconnect").is_none());

    runtime.click("device-screen");
    runtime.click("device:home");
    until(&mut runtime, "the touch and the button", |_| {
        let log = home.hub_log();
        log.contains(r#"input {"type":"touch","action":"up""#)
            && log.contains(r#"input {"type":"home"}"#)
    });

    // While the video plays its pictures are shown (the stand-in's loop is not quite still) and no
    // screenshots are taken.
    let shots = || home.hub_log().matches("/api/screenshot").count();
    let before = shots();
    let drawn = draws(&mut runtime, |passed| passed > Duration::from_secs(2));
    assert!(drawn > 0, "the video stands still");
    assert_eq!(shots() - before, 0);

    // The hinge is read and set through the server's proxy.
    until(&mut runtime, "the hinge", |runtime| {
        runtime.find("device:fold").is_some()
    });
    runtime.click("device:fold");
    until(&mut runtime, "the fold", |_| {
        home.hub_log()
            .contains("POST /vendor/serve-emu/api/fold?device=emulator-5554")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn two_panes_on_one_device_share_one_stream() {
    let mut runtime = scene("beside-streaming");
    let main = runtime.state.main().expect("the main screen");
    let panes = ["t1", "t3"].map(|thread| main.pane_of(thread).expect("a pane"));
    runtime.update(|app, _| beside(app.main_mut().expect("the main screen"), panes));
    settle(&mut runtime);
    // Each has the device in a pane of its own beside it.
    let main = runtime.state.main().expect("the main screen");
    let showing = |main: &Main| matches!(main.surface(), Some(Surface::Device(Some(_))));
    let panes = main.panes().into_iter();
    let panes = panes.filter(|pane| main.with_pane(*pane, showing) == Some(true));
    let panes: Vec<_> = panes.collect();
    let panes: [_; 2] = panes.try_into().expect("two panes with it");
    let streams = |runtime: &Runtime<App>| {
        // Only the screens' streams: a pane also ends its read of the hinge.
        let mut seen = Vec::new();
        for action in actions(runtime) {
            match action {
                Action::Screen { number, .. } => seen.push(("watch", *number)),
                Action::Unwatch { number } if seen.contains(&("watch", *number)) => {
                    seen.push(("end", *number));
                }
                _ => {}
            }
        }
        seen
    };
    let lives = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        panes.map(|pane| {
            let live = main.pane_ref(pane)?.device.live.as_ref()?;
            Some((live.size, live.input))
        })
    };
    let first = streams(&runtime);
    assert!(matches!(first.as_slice(), [("watch", _)]), "{first:?}");
    screen_says(&mut runtime, Seen::Size(90, 200));
    screen_says(
        &mut runtime,
        Seen::Said(json!({"type": "input", "connected": true})),
    );
    assert_eq!(lives(&runtime), [Some((Some((90, 200)), true)); 2]);

    // Asked for again in one pane: one new stream for both.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.in_pane(panes[1], Main::reconnect_device);
    });
    settle(&mut runtime);
    let again = streams(&runtime);
    assert!(
        matches!(again.as_slice(), [("watch", a), ("end", b), ("watch", c)] if a == b && a != c),
        "{again:?}"
    );

    // One pane closes and the other keeps the stream.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.in_pane(panes[1], |main| {
            main.close_shown_tab();
        });
    });
    settle(&mut runtime);
    assert_eq!(streams(&runtime).len(), 3);
    assert_eq!(lives(&runtime)[0], Some((None, false)));
}

#[test]
fn a_device_floats_over_the_chat_and_goes_back_into_the_panel() {
    let mut runtime = scene("device");
    let watches = watched(&runtime).len();
    runtime.click("device:more");
    settle(&mut runtime);
    runtime.click("device-float");
    settle(&mut runtime);
    assert!(named(&runtime, "Floating device preview"));
    assert!(runtime.find("device:home").is_none(), "the panel is gone");
    // The same stream goes on, and the screen there takes the pointer.
    assert_eq!(watched(&runtime).len(), watches);
    let before = told(&runtime).len();
    runtime.click("device-screen");
    assert_eq!(told(&runtime).len(), before + 2);

    runtime.click("float-dock");
    settle(&mut runtime);
    assert!(!named(&runtime, "Floating device preview"));
    assert!(runtime.find("device:home").is_some());

    // A session that ends takes its player with it.
    runtime.click("device:more");
    settle(&mut runtime);
    runtime.click("device-float");
    settle(&mut runtime);
    let thread = thread(&runtime);
    server_says(&mut runtime, state(&thread, &[]));
    assert!(!named(&runtime, "Floating device preview"));
}

#[test]
fn a_devices_tab_is_renamed_and_floating_over_chat_is_chosen_for_good() {
    let mut runtime = scene("device");
    let tab = "thread-tab:";
    let elements = runtime.elements();
    let key = { elements.iter() }
        .filter(|one| one.accessible_name.as_deref() == Some("Pixel 9"))
        .find_map(|one| one.key.clone().filter(|key| key.starts_with(tab)))
        .expect("the device's tab");
    let (x, y) = runtime.find(&key).expect("its place");
    for _ in 0..2 {
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    assert!(runtime.find("device-rename").is_some());
    enter(&mut runtime, "Test phone");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("device-rename").is_none());
    assert!(named(&runtime, "Test phone"));
    // An empty name gives the device's own again.
    for _ in 0..2 {
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Backspace));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(named(&runtime, "Pixel 9"));
    assert!(!named(&runtime, "Test phone"));
}

#[test]
fn a_hosts_tools_that_failed_are_started_again() {
    let mut runtime = scene("device");
    let thread = thread(&runtime);
    let mut failed = state(&thread, &["emulator-5554"]);
    failed["supportsHostRetry"] = json!(true);
    failed["hostStatuses"]["local"] = json!({"status": "failed", "detail": "No room left."});
    server_says(&mut runtime, failed);
    assert!(named(&runtime, "This machine: No room left."));
    runtime.click("device-host-retry:local");
    settle(&mut runtime);
    let (_, payload) = calls(&runtime, "device.list").pop().expect("a call");
    assert_eq!(payload, json!({"retryHostId": "local"}));
    // Once at a time.
    let before = calls(&runtime, "device.list").len();
    runtime.click("device-host-retry:local");
    settle(&mut runtime);
    assert_eq!(calls(&runtime, "device.list").len(), before);
}

#[test]
fn float_over_chat_is_kept_among_the_devices_settings() {
    let mut runtime = scene("devices");
    let on = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.device().on(FLOAT_OVER)
    };
    assert!(!on(&runtime));
    runtime.click("device-switch:Float over chat");
    settle(&mut runtime);
    assert!(on(&runtime));
}
