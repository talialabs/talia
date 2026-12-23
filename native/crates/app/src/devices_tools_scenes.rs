//! Made-up data for pictures of the tools of a device.

use serde_json::{Value, json};
use talia_native_client::devices::{Platform, Target};
use talia_native_client::{Action, Event};

use crate::app::devices::DeviceTab;
use crate::app::right::Surface;
use crate::app::{App, Main, Server};
use crate::devices_scenes;

/// What an emulator says of itself.
#[must_use]
pub fn detail() -> Value {
    json!({
        "hostId": "local", "deviceId": "emulator-5554", "readAt": "2026-12-22T10:00:00.000Z",
        "settings": {"appearance": "light", "textSize": "default", "reduceMotion": false,
                     "networkEnabled": true},
        "foregroundApp": {"id": "dev.example.lighthouse"},
    })
}

/// Answers the last request of this method.
pub fn answers(main: &mut Main, method: &str, value: Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    }
}

fn open(main: &mut Main) {
    answers(main, "device.detail", detail());
    main.devices_tools.panel = true;
}

/// An emulator with its tools open.
pub fn tools(app: &mut App, dark: bool) {
    devices_scenes::screen(app, dark);
    if let Some(main) = app.main_mut() {
        open(main);
    }
}

/// An iPhone simulator with its tools open.
pub fn phone(app: &mut App, dark: bool) {
    devices_scenes::screen(app, dark);
    let Some(main) = app.main_mut() else { return };
    let thread = main.thread_id().unwrap_or_default().to_owned();
    let mut state = devices_scenes::state(&thread, &[]);
    state["devices"] = json!([{"hostId": "local", "id": "PHONE", "platform": "ios",
        "name": "iPhone 18", "version": "iOS 27", "booted": true, "physical": false}]);
    state["sessions"] = json!([{"threadId": thread, "hostId": "local", "deviceId": "PHONE",
        "platform": "ios", "openedAt": "2026-12-22T10:00:00.000Z"}]);
    devices_scenes::says(main, state);
    let tab = DeviceTab {
        target: Target {
            host: "local".into(),
            device: "PHONE".into(),
        },
        platform: Platform::Ios,
        name: "iPhone 18".into(),
    };
    main.put_surface(&thread, Surface::Device(Some(tab)), &Surface::Device(None));
    main.sync_devices();
    let mut said = detail();
    said["deviceId"] = json!("PHONE");
    said["foregroundApp"] = Value::Null;
    said["settings"] = json!({"appearance": "light", "textSize": "default",
        "reduceMotion": false, "increaseContrast": false, "reduceTransparency": true,
        "showBorders": false, "liquidGlass": "clear", "colorFilter": "none"});
    answers(main, "device.detail", said);
    main.devices_tools.panel = true;
}
