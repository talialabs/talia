//! The sparse form of the settings (`contracts/src/settings.ts:1790-1998`): a
//! client that has upstream's defaults is sent only what differs from them.

use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::schema;

/// `SERVER_SETTINGS_DEFAULTS_DIGEST`, taken from upstream by
/// `tests/upstream/record.sh`.
const DIGEST: &str = include_str!("settings-defaults-digest");

/// The keys whose objects lose their default members one by one.
const NESTED: [&str; 5] = [
    "storageCleanup",
    "agentFeedback",
    "cloudSpeechCredentials",
    "observability",
    "sourceControlWritingStyle",
];

/// Maps a client can rebuild from `projectSettingsOverrides`, each with the
/// field of an entry it mirrors.
const DERIVED: [(&str, &str); 3] = [
    (
        "projectAgentBrowserAccessOverrides",
        "enableAgentBrowserAccess",
    ),
    ("projectAutoPullOverrides", "defaultAutoPull"),
    ("projectScriptOverrides", "defaultProjectScripts"),
];

/// Whether a request's payload asked for this form, with the client's digest
/// of the defaults it has.
pub(crate) fn asked(input: &Value, flag: &str) -> bool {
    input[flag] == true && input["settingsDefaultsDigest"] == DIGEST.trim()
}

/// Equal as JSON from JavaScript is: `1` and `1.0` are one number, and the
/// order of an object's keys does not matter.
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => left.as_f64() == right.as_f64(),
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(a, b)| same(a, b))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, a)| right.get(key).is_some_and(|b| same(a, b)))
        }
        _ => left == right,
    }
}

fn differs(value: &Value, default: Option<&Value>) -> bool {
    default.is_none_or(|default| !same(value, default))
}

/// `DEFAULT_SERVER_SETTINGS`, encoded.
fn defaults() -> &'static Value {
    static DEFAULTS: OnceLock<Value> = OnceLock::new();
    DEFAULTS.get_or_init(|| {
        schema::default_settings()
            .and_then(|defaults| schema::encode("ServerSettings", &defaults))
            .unwrap_or_else(|error| {
                tracing::error!(%error, "failed to encode the default settings");
                Value::Null
            })
    })
}

fn derived(overrides: Option<&Value>, field: &str) -> Value {
    let entries = overrides.and_then(Value::as_object).into_iter().flatten();
    Value::Object(
        entries
            .filter_map(|(project, entry)| Some((project.clone(), entry.get(field)?.clone())))
            .collect(),
    )
}

/// `stripDefaultEncodedServerSettings`: `settings` as encoded for a client,
/// without what it has anyway.
pub(crate) fn sparse(settings: &Value) -> Map<String, Value> {
    let overrides = settings.get("projectSettingsOverrides");
    let mut sparse = Map::new();
    for (key, value) in settings.as_object().into_iter().flatten() {
        if let Some((_, field)) = DERIVED.iter().find(|(map, _)| map == key) {
            if !same(value, &derived(overrides, field)) {
                sparse.insert(key.clone(), value.clone());
            }
            continue;
        }
        let default = defaults().get(key);
        if NESTED.contains(&key.as_str())
            && let Some(members) = value.as_object()
            && let Some(default) = default.and_then(Value::as_object)
        {
            let changed: Map<String, Value> = members
                .iter()
                .filter(|(name, value)| differs(value, default.get(*name)))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect();
            if !changed.is_empty() {
                sparse.insert(key.clone(), Value::Object(changed));
            }
            continue;
        }
        if differs(value, default) {
            sparse.insert(key.clone(), value.clone());
        }
    }
    sparse
}

/// `diffServerSettingsWire`: the payload of `settingsPatched`.
pub(crate) fn patch(previous: &Value, next: &Value) -> Value {
    let previous = sparse(previous);
    let next = sparse(next);
    let reset: Vec<Value> = previous
        .keys()
        .filter(|key| !next.contains_key(*key))
        .map(|key| Value::String(key.clone()))
        .collect();
    let set: Map<String, Value> = next
        .into_iter()
        .filter(|(key, value)| differs(value, previous.get(key)))
        .collect();
    if reset.is_empty() {
        json!({ "set": set })
    } else {
        json!({ "set": set, "reset": reset })
    }
}
