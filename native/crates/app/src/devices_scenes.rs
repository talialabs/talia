//! Made-up data for pictures of devices in the panel.

use serde_json::{Value, json};
use talia_native_client::browser::stream::Seen;
use talia_native_client::devices::Target;
use talia_native_client::{Action, Event, News};

use crate::app::devices::DeviceTab;
use crate::app::right::Surface;
use crate::app::{App, Main, PaneId, Server};
use crate::scenes;

/// The size of the invented screen.
pub const SCREEN: (u32, u32) = (360, 780);

/// The number of the last stream of this method, or of the last watched screen.
fn last(main: &Main, of: impl Fn(&Action) -> Option<u64>) -> Option<u64> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(of)
}

fn device(id: &str, platform: &str, name: &str, version: &str, booted: bool) -> Value {
    json!({"hostId": "local", "id": id, "platform": platform, "name": name,
           "version": version, "booted": booted, "physical": false})
}

/// A machine with an Android SDK and no Xcode. `open` names a device the thread has open.
#[must_use]
pub fn state(thread: &str, open: &[&str]) -> Value {
    let sessions: Vec<Value> = (open.iter())
        .map(|id| {
            json!({"threadId": thread, "hostId": "local", "deviceId": id, "platform": "android",
                   "openedAt": "2026-12-22T10:00:00.000Z"})
        })
        .collect();
    json!({
        "hostStatus": "ready",
        "hostStatuses": {"local": {"status": "ready"}},
        "hosts": [{"id": "local", "label": "This machine", "kind": "local", "platforms": [
            {"platform": "ios", "available": false,
             "reason": "iOS Simulators need a Mac with Xcode."},
            {"platform": "android", "available": true},
        ], "hubInstalled": true, "agentDeviceInstalled": true}],
        "devices": [
            device("emulator-5554", "android", "Pixel 9", "Android 16", true),
            device("Tablet", "android", "Lighthouse Tablet", "Android 15", false),
            device("small", "android", "Small Phone", "Android 14", false),
        ],
        "sessions": sessions,
        "onboardingCompleted": true,
        "agentAccessEnabled": true,
        "hubBasePath": "/api/device-hub",
        "revision": 1,
    })
}

/// The server says this of its devices.
pub fn says(main: &mut Main, state: Value) {
    let followed = |action: &Action| match action {
        Action::Follow { number, follow } if follow.method == "subscribeDeviceState" => {
            Some(*number)
        }
        _ => None,
    };
    if let Some(number) = last(main, followed) {
        let news = News::Values(vec![state]);
        main.heard(Event::Streamed { number, news });
    }
}

/// What the watched screen says.
pub fn seen(main: &mut Main, seen: Seen) {
    let watched = |action: &Action| match action {
        Action::Screen { number, .. } => Some(*number),
        _ => None,
    };
    if let Some(number) = last(main, watched) {
        main.heard(Event::Seen { number, seen });
    }
}

/// The panel with its list of devices, the server having said `state`.
fn panel(app: &mut App, dark: bool, state: impl Fn(&str) -> Value) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_surface(Surface::Device(None));
    let thread = main.thread_id().unwrap_or_default().to_owned();
    says(main, state(&thread));
}

pub fn list(app: &mut App, dark: bool) {
    panel(app, dark, |thread| state(thread, &[]));
}

/// The first look, before device support is switched on.
pub fn setup(app: &mut App, dark: bool) {
    panel(app, dark, |_| {
        json!({
            "hostStatus": "disabled", "hostStatuses": {}, "hosts": [], "devices": [],
            "sessions": [], "onboardingCompleted": false, "agentAccessEnabled": false,
        })
    });
}

/// A machine without any of the tools.
pub fn none(app: &mut App, dark: bool) {
    panel(app, dark, |thread| {
        let mut state = state(thread, &[]);
        state["devices"] = json!([]);
        state["hosts"][0]["platforms"][1] = json!({"platform": "android", "available": false,
            "reason": "Android SDK was not found. Install it with Android Studio or set \
                       ANDROID_HOME to its location."});
        state
    });
}

/// An invented home screen: a sky, a clock and rows of apps.
fn drawn() -> Vec<u8> {
    let (width, height) = SCREEN;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let inside = |left: u32, top: u32, wide: u32, high: u32| {
                (left..left + wide).contains(&x) && (top..top + high).contains(&y)
            };
            let app = (0..4u32)
                .flat_map(|row| (0..4u32).map(move |column| (row, column)))
                .find(|(row, column)| inside(28 + column * 82, 330 + row * 92, 58, 58));
            let colour: [u8; 3] = if inside(100, 90, 160, 54) || inside(120, 160, 120, 14) {
                [240, 244, 250]
            } else if let Some((row, column)) = app {
                const APPS: [[u8; 3]; 5] = [
                    [230, 120, 50],
                    [80, 170, 120],
                    [200, 90, 140],
                    [240, 200, 90],
                    [110, 140, 220],
                ];
                APPS[((row * 3 + column) % 5) as usize]
            } else if inside(24, 700, 312, 52) {
                [70, 96, 140]
            } else {
                let shade = u8::try_from(y * 60 / height).unwrap_or(0);
                [28 + shade / 2, 52 + shade, 92 + shade]
            };
            rgba.extend_from_slice(&colour);
            rgba.push(255);
        }
    }
    rgba
}

/// One emulator of the thread's, its screen shown.
pub fn screen(app: &mut App, dark: bool) {
    panel(app, dark, |thread| state(thread, &[]));
    let Some(main) = app.main_mut() else { return };
    let tab = DeviceTab {
        target: Target {
            host: "local".into(),
            device: "emulator-5554".into(),
        },
        platform: talia_native_client::devices::Platform::Android,
        name: "Pixel 9".into(),
    };
    let thread = main.thread_id().unwrap_or_default().to_owned();
    main.put_surface(
        &thread,
        &Surface::Device(Some(tab)),
        &Surface::Device(None),
        true,
    );
    says(main, state(&thread, &["emulator-5554"]));
    if let Some(live) = &main.device.live {
        live.picture.set(SCREEN.0, SCREEN.1, drawn());
    }
    seen(main, Seen::Size(SCREEN.0, SCREEN.1));
    seen(
        main,
        Seen::Said(json!({"type": "input", "connected": true})),
    );
}

/// The same, an emulator that says its hinge is open.
pub fn fold(app: &mut App, dark: bool) {
    screen(app, dark);
    let Some(main) = app.main_mut() else { return };
    let read = |action: &Action| match action {
        Action::DeviceHub { number, .. } => Some(*number),
        _ => None,
    };
    if let Some(number) = last(main, read) {
        let fold = json!({"ok": true,
            "fold": {"supported": true, "posture": "opened", "hingeAngle": 180}});
        main.heard(Event::Seen {
            number,
            seen: Seen::Said(fold),
        });
    }
}

/// The same, a screen that says it has a Duo's hinge.
pub fn duo(app: &mut App, dark: bool) {
    screen(app, dark);
    let Some(main) = app.main_mut() else { return };
    seen(
        main,
        Seen::Said(
            json!({"type": "screen", "width": SCREEN.0, "height": SCREEN.1,
            "orientation": "portrait", "screenId": 3, "supportsHingeAngle": true,
            "hingeAngle": 180, "hingePose": Value::Null}),
        ),
    );
}

/// The same, floated over the conversation.
pub fn floating(app: &mut App, dark: bool) {
    screen(app, dark);
    let Some(main) = app.main_mut() else { return };
    if let Some(Surface::Device(Some(tab))) = main.surface() {
        let tab = tab.clone();
        main.float_device(tab);
    }
}

/// The same, its video given up: screenshots, and the line that says why.
pub fn slow(app: &mut App, dark: bool) {
    screen(app, dark);
    let Some(main) = app.main_mut() else { return };
    seen(
        main,
        Seen::Said(json!({"type": "video", "slow": "the video could not be read"})),
    );
}

/// Two threads side by side, both showing the one emulator. `panes` are theirs.
pub fn beside(main: &mut Main, panes: [PaneId; 2]) {
    let tab = DeviceTab {
        target: Target {
            host: "local".into(),
            device: "emulator-5554".into(),
        },
        platform: talia_native_client::devices::Platform::Android,
        name: "Pixel 9".into(),
    };
    let mut threads = Vec::new();
    for pane in panes {
        main.in_pane(pane, |main| {
            main.open_surface(Surface::Device(None));
            let thread = main.thread_id().unwrap_or_default().to_owned();
            let (now, list) = (Surface::Device(Some(tab.clone())), Surface::Device(None));
            main.put_surface(&thread, &now, &list, true);
            threads.push(thread);
        });
        // The side panel is of one thread alone.
        crate::beside_scenes::to_tabs(main);
    }
    let mut state = state("", &[]);
    state["sessions"] = (threads.iter())
        .map(|thread| {
            json!({"threadId": thread, "hostId": "local", "deviceId": "emulator-5554",
                   "platform": "android", "openedAt": "2026-12-22T10:00:00.000Z"})
        })
        .collect();
    says(main, state);
}
