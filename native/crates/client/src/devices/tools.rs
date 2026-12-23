//! The tools beside a device's picture: what the server reads of a device, what can be changed, and
//! the lists the choices come from (the web app's `DeviceToolsPanel.tsx`, held against it by
//! `tests/upstream/device_tools.mjs`).

use serde_json::{Value, json};

use super::{Platform, Target};
use crate::client::Call;

/// A value on the wire and what it is called.
pub type Named = (&'static str, &'static str);

pub const TEXT_SIZES: &[Named] = &[
    ("small", "Small"),
    ("default", "Default"),
    ("large", "Large"),
    ("extra-large", "Extra large"),
];

pub const ORIENTATIONS: &[Named] = &[
    ("portrait", "Portrait"),
    ("landscape_left", "Landscape left"),
    ("portrait_upside_down", "Upside down"),
    ("landscape_right", "Landscape right"),
];

const IOS_PERMISSIONS: &[Named] = &[
    ("camera", "Camera"),
    ("microphone", "Microphone"),
    ("photos", "Photos"),
    ("contacts", "Contacts"),
    ("calendar", "Calendar"),
    ("reminders", "Reminders"),
    ("location", "Location"),
    ("notifications", "Notifications"),
    ("motion", "Motion"),
    ("media-library", "Media library"),
    ("faceid", "Face ID"),
];

const ANDROID_PERMISSIONS: &[Named] = &[
    ("camera", "Camera"),
    ("microphone", "Microphone"),
    ("photos", "Photos"),
    ("contacts", "Contacts"),
    ("calendar", "Calendar"),
    ("location", "Location"),
    ("notifications", "Notifications"),
    ("motion", "Physical activity"),
];

/// Places to stand at: name, latitude, longitude.
pub const PRESETS: &[(&str, f64, f64)] = &[
    ("San Francisco", 37.7749, -122.4194),
    ("New York", 40.7128, -74.006),
    ("London", 51.5074, -0.1278),
    ("Stockholm", 59.3293, 18.0686),
    ("Tokyo", 35.6762, 139.6503),
];

#[must_use]
pub fn permissions(platform: Platform) -> &'static [Named] {
    match platform {
        Platform::Ios => IOS_PERMISSIONS,
        Platform::Android => ANDROID_PERMISSIONS,
    }
}

/// What a device says of itself (`DeviceDetail`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    /// Whether it is dark, when it says.
    pub dark: Option<bool>,
    pub text_size: Option<&'static str>,
    /// The app in front.
    pub app: Option<String>,
}

impl Detail {
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let settings = value["settings"].as_object()?;
        let get = |key: &str| settings.get(key).and_then(Value::as_str);
        let size = get("textSize");
        Some(Self {
            dark: match get("appearance") {
                Some("light") => Some(false),
                Some("dark") => Some(true),
                _ => None,
            },
            text_size: (TEXT_SIZES.iter()).find_map(|(one, _)| (size == Some(one)).then_some(*one)),
            app: value["foregroundApp"]["id"].as_str().map(str::to_owned),
        })
    }
}

/// What is decided of an app's right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Grant,
    Revoke,
    Reset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Appearance {
        dark: bool,
    },
    TextSize(&'static str),
    Orientation(&'static str),
    Location {
        latitude: f64,
        longitude: f64,
    },
    ClearLocation,
    Permission {
        app: String,
        permission: &'static str,
        decision: Decision,
    },
}

fn payload(target: &Target) -> Value {
    json!({"hostId": target.host, "deviceId": target.device})
}

/// The device's settings and the app in front.
#[must_use]
pub fn detail(target: &Target) -> Call {
    Call::read("device.detail", payload(target))
}

/// Does one thing to the device. The answer is what [`detail`] would say afterwards.
#[must_use]
pub fn action(target: &Target, action: &Action) -> Call {
    let mut body = payload(target);
    let (name, rest) = match action {
        Action::Appearance { dark } => (
            "setAppearance",
            json!({"value": if *dark { "dark" } else { "light" }}),
        ),
        Action::TextSize(size) => ("setTextSize", json!({"value": size})),
        Action::Orientation(way) => ("setOrientation", json!({"value": way})),
        Action::Location {
            latitude,
            longitude,
        } => (
            "setLocation",
            json!({"latitude": latitude, "longitude": longitude}),
        ),
        Action::ClearLocation => ("clearLocation", json!({})),
        Action::Permission {
            app,
            permission,
            decision,
        } => {
            let decision = match decision {
                Decision::Grant => "grant",
                Decision::Revoke => "revoke",
                Decision::Reset => "reset",
            };
            let rest = json!({"appId": app, "permission": permission, "decision": decision});
            ("setPermission", rest)
        }
    };
    body["type"] = name.into();
    if let (Some(body), Value::Object(rest)) = (body.as_object_mut(), rest) {
        body.extend(rest);
    }
    Call::change("device.action", body)
}

/// JavaScript's `String.prototype.trim`: Unicode's spaces and the byte order mark, not U+0085.
fn trimmed(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// JavaScript's `Number` of a text that is not blank.
fn number(text: &str) -> Option<f64> {
    let text = trimmed(text);
    let radix = match text.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let digits = &text[2..];
        // `from_str_radix` also takes a sign.
        if digits.starts_with(['+', '-']) {
            return None;
        }
        return u64::from_str_radix(digits, radix).ok().map(|n| {
            #[expect(clippy::cast_precision_loss, reason = "only up to 180 is used")]
            let n = n as f64;
            n
        });
    }
    // Rust also reads `inf` and `nan`, which are beyond any coordinate or not numbers.
    text.parse().ok()
}

/// The place that was typed, when the web app would send it.
#[must_use]
pub fn location(latitude: &str, longitude: &str) -> Option<(f64, f64)> {
    let one = |text: &str, most: f64| {
        let value = number(text).filter(|_| !trimmed(text).is_empty())?;
        (value.abs() <= most).then_some(value)
    };
    Some((one(latitude, 90.0)?, one(longitude, 180.0)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!(
            "../../tests/upstream/expected/device-tools.json"
        ))
        .expect("JSON")
    }

    fn named(list: &[Named]) -> Value {
        list.iter()
            .map(|(value, label)| json!({"value": value, "label": label}))
            .collect()
    }

    #[test]
    fn the_lists_are_the_web_apps() {
        let web = expected();
        assert_eq!(named(TEXT_SIZES), web["TEXT_SIZES"]);
        assert_eq!(named(ORIENTATIONS), web["ORIENTATIONS"]);
        assert_eq!(named(IOS_PERMISSIONS), web["IOS_PERMISSIONS"]);
        assert_eq!(named(ANDROID_PERMISSIONS), web["ANDROID_PERMISSIONS"]);
        let presets: Value = PRESETS
            .iter()
            .map(|(label, latitude, longitude)| {
                json!({"label": label, "latitude": latitude, "longitude": longitude})
            })
            .collect();
        assert_eq!(presets, web["LOCATION_PRESETS"]);
    }

    #[test]
    fn the_coordinates_that_are_sent_are_the_web_apps() {
        for case in expected()["coordinates"].as_array().expect("cases") {
            let text = |at: usize| case[at].as_str().expect("a text");
            let ours = location(text(0), text(1));
            let theirs = case[2].as_array().map(|pair| {
                let side = |at: usize| pair[at].as_f64().expect("a number");
                (side(0), side(1))
            });
            assert_eq!(ours, theirs, "{case}");
        }
    }

    #[test]
    fn an_action_names_the_device_beside_what_it_does() {
        let target = Target {
            host: "local".into(),
            device: "one".into(),
        };
        let call = action(
            &target,
            &Action::Permission {
                app: "dev.app".into(),
                permission: "camera",
                decision: Decision::Revoke,
            },
        );
        assert_eq!(call.method, "device.action");
        assert_eq!(
            call.payload,
            json!({"hostId": "local", "deviceId": "one", "type": "setPermission",
                   "appId": "dev.app", "permission": "camera", "decision": "revoke"})
        );
    }
}
