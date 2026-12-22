//! Background activity settings (`shared/backgroundActivitySettings.ts`).
//! Durations are milliseconds.

use serde_json::{Value, json};

use crate::value::{Object, object, str_at};

/// The two durations the settings also hold on their own.
const GIT: &str = "automaticGitFetchInterval";
const HEALTH: &str = "providerHealthRefreshInterval";

/// Every override, in the order upstream writes them, with its value in the
/// `performance`, `balanced` and `battery-saver` presets.
const FIELDS: [(&str, [Preset; 3]); 8] = {
    use Preset::{Flag, Millis};
    [
        (GIT, [Millis(15_000), Millis(30_000), Millis(0)]),
        (HEALTH, [Millis(60_000), Millis(300_000), Millis(900_000)]),
        (
            "hostPowerMonitorActiveInterval",
            [Millis(30_000), Millis(30_000), Millis(60_000)],
        ),
        (
            "hostPowerMonitorIdleInterval",
            [Millis(120_000), Millis(300_000), Millis(600_000)],
        ),
        ("pauseWhenHostLocked", [Flag(true), Flag(true), Flag(true)]),
        (
            "pauseWhenHostLowPower",
            [Flag(false), Flag(true), Flag(true)],
        ),
        (
            "pauseWhenClientLowPower",
            [Flag(false), Flag(true), Flag(true)],
        ),
        ("pauseWhenOnBattery", [Flag(false), Flag(false), Flag(true)]),
    ]
};

const DEFAULT_PROFILE: &str = "balanced";

#[derive(Clone, Copy)]
enum Preset {
    Millis(u32),
    Flag(bool),
}

impl Preset {
    fn value(self) -> Value {
        match self {
            Self::Millis(millis) => json!(millis),
            Self::Flag(flag) => json!(flag),
        }
    }
}

fn column(profile: &str) -> usize {
    match profile {
        "performance" => 0,
        "battery-saver" => 2,
        _ => 1,
    }
}

/// Numbers compare as JavaScript compares them, whole or not.
fn same(left: &Value, right: &Value) -> bool {
    match (left.as_f64(), right.as_f64()) {
        (Some(left), Some(right)) => left.total_cmp(&right).is_eq(),
        _ => left == right,
    }
}

/// `getBackgroundActivityBaseProfile`.
pub(crate) fn base_profile(activity: &Value) -> String {
    let profile = str_at(activity, "profile").unwrap_or(DEFAULT_PROFILE);
    if profile == "custom" {
        str_at(activity, "baseProfile")
            .unwrap_or(DEFAULT_PROFILE)
            .to_owned()
    } else {
        profile.to_owned()
    }
}

/// `resolveBackgroundActivitySettings`: every field with what applies.
pub(crate) fn resolve(activity: &Value) -> Object {
    let base = base_profile(activity);
    let overrides = (str_at(activity, "profile") == Some("custom"))
        .then(|| object(activity, "overrides"))
        .flatten();
    let mut resolved = Object::new();
    resolved.insert("profile".to_owned(), json!(base));
    for (field, presets) in FIELDS {
        let value = overrides
            .and_then(|overrides| overrides.get(field))
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| presets[column(&base)].value());
        resolved.insert(field.to_owned(), value);
    }
    resolved
}

/// `normalizeBackgroundActivitySettings`: only what differs from the preset
/// stays.
pub(crate) fn normalize(activity: &Value) -> Value {
    if str_at(activity, "profile") != Some("custom") {
        return json!({
            "schemaVersion": 1,
            "profile": activity.get("profile").cloned().unwrap_or_else(|| json!(DEFAULT_PROFILE)),
            "overrides": {},
        });
    }
    let base = base_profile(activity);
    let resolved = resolve(activity);
    let mut overrides = Object::new();
    for (field, presets) in FIELDS {
        let value = &resolved[field];
        if !same(value, &presets[column(&base)].value()) {
            overrides.insert(field.to_owned(), value.clone());
        }
    }
    if overrides.is_empty() {
        return json!({ "schemaVersion": 1, "profile": base, "overrides": {} });
    }
    json!({ "schemaVersion": 1, "profile": "custom", "baseProfile": base, "overrides": overrides })
}

/// `resolveServerBackgroundActivitySettings`: settings from before
/// `backgroundActivity` speak through the older fields.
fn resolve_for_server(settings: &Value) -> Object {
    let null = Value::Null;
    let activity = settings.get("backgroundActivity").unwrap_or(&null);
    let is_default = str_at(activity, "profile") == Some(DEFAULT_PROFILE)
        && activity.get("baseProfile").is_none()
        && object(activity, "overrides").is_none_or(Object::is_empty);
    let legacy = str_at(settings, "backgroundActivityProfile").unwrap_or(DEFAULT_PROFILE);
    // The git and health intervals, with their value in a profile.
    let own = |index: usize, profile: &str| {
        let (field, presets) = FIELDS[index];
        let preset = presets[column(profile)].value();
        let value = settings
            .get(field)
            .cloned()
            .unwrap_or_else(|| preset.clone());
        (field, value, preset)
    };
    let has_legacy_overrides = legacy != DEFAULT_PROFILE
        || (0..2).any(|index| {
            let (_, value, default) = own(index, DEFAULT_PROFILE);
            !same(&value, &default)
        });
    if !(is_default && has_legacy_overrides) {
        return resolve(activity);
    }
    let mut overrides = Object::new();
    for index in 0..2 {
        let (field, value, preset) = own(index, legacy);
        if !same(&value, &preset) {
            overrides.insert(field.to_owned(), value);
        }
    }
    let profile = if overrides.is_empty() {
        legacy
    } else {
        "custom"
    };
    resolve(&json!({
        "schemaVersion": 1,
        "profile": profile,
        "baseProfile": legacy,
        "overrides": overrides,
    }))
}

/// `normalizeServerBackgroundActivitySettings`.
pub(crate) fn normalize_for_server(settings: &Value) -> Value {
    let mut resolved = resolve_for_server(settings);
    let base = resolved.shift_remove("profile");
    normalize(&json!({
        "schemaVersion": 1,
        "profile": "custom",
        "baseProfile": base,
        "overrides": resolved,
    }))
}
