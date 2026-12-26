//! What goes into `settings.json`: the settings without their defaults, pretty
//! printed (`serverSettings.ts:880-930`, `1069-1096`).

use std::path::Path;

use serde_json::Value;

use crate::atomic::write_atomically;
use crate::schema;
use crate::service::SettingsError;
use crate::value::Object;

/// Keys whose value is written whole or not at all.
const ATOMIC_KEYS: [&str; 8] = [
    "backgroundActivity",
    "automaticGitFetchInterval",
    "providerHealthRefreshInterval",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "textGenerationModelSelection",
    "fallbackModelSelection",
    "pullRequestMergeMethod",
];

/// `stripDefaultServerSettings`; `None` when nothing differs.
fn strip(current: &Value, default: Option<&Value>, whole: &[&str]) -> Option<Value> {
    match (current, default) {
        (Value::Array(_), _) | (_, Some(Value::Array(_))) => {
            (default != Some(current)).then(|| current.clone())
        }
        (Value::Object(current), Some(Value::Object(default))) => {
            let mut next = Object::new();
            for (key, value) in current {
                let default = default.get(key);
                let kept = if whole.contains(&key.as_str()) {
                    (default != Some(value)).then(|| value.clone())
                } else {
                    strip(value, default, whole)
                };
                if let Some(kept) = kept {
                    next.insert(key.clone(), kept);
                }
            }
            (!next.is_empty()).then_some(Value::Object(next))
        }
        _ => (default != Some(current)).then(|| current.clone()),
    }
}

/// The keys whose value is one, though it may be an object.
pub(crate) fn whole_keys(defaults: &Value) -> Vec<&str> {
    let mut whole = ATOMIC_KEYS.to_vec();
    // A key that defaults to `null` holds one whole value too.
    let nulls = defaults.as_object().into_iter().flatten();
    whole.extend(
        nulls
            .filter(|(_, value)| value.is_null())
            .map(|(key, _)| key.as_str()),
    );
    whole
}

/// The file's text for `settings`.
pub(crate) fn contents(settings: &Value) -> Result<String, SettingsError> {
    let defaults = schema::default_settings()?;
    let whole = whole_keys(&defaults);
    let sparse =
        strip(settings, Some(&defaults), &whole).unwrap_or_else(|| Value::Object(Object::new()));
    let encoded = schema::encode("ServerSettings", &sparse)?;
    Ok(format!("{}\n", talia_json::stringify_pretty(&encoded)))
}

pub(crate) fn write(path: &Path, settings: &Value) -> Result<(), SettingsError> {
    write_atomically(path, contents(settings)?.as_bytes()).map_err(|source| SettingsError::Write {
        path: path.to_owned(),
        source,
    })
}
