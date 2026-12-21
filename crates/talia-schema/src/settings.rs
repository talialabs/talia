//! The sparse server settings envelope of upstream's `settings.ts`.

use serde::Deserialize;

use crate::ast::Literal;
use crate::transform::object;
use crate::value::{Map, Value};

const LEGACY_AGENT_BROWSER: &str = "projectAgentBrowserAccessOverrides";
const LEGACY_AUTO_PULL: &str = "projectAutoPullOverrides";
const LEGACY_SCRIPTS: &str = "projectScriptOverrides";

/// The per-project records older settings kept beside `projectSettingsOverrides`.
fn legacy_overrides(overrides: &Value) -> [(&'static str, Map); 3] {
    let mut derived = [
        (LEGACY_AGENT_BROWSER, Map::new()),
        (LEGACY_AUTO_PULL, Map::new()),
        (LEGACY_SCRIPTS, Map::new()),
    ];
    for (project, entry) in overrides.as_object().into_iter().flatten() {
        let fields = [
            "enableAgentBrowserAccess",
            "defaultAutoPull",
            "defaultProjectScripts",
        ];
        for ((_, record), field) in derived.iter_mut().zip(fields) {
            let value = entry.get(field);
            if value.is_defined() {
                record.insert(project.clone(), value.clone());
            }
        }
    }
    derived
}

/// `sameJsonValue`: equal as JSON, a property that is `undefined` being absent.
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => {
            (a.is_nan() && b.is_nan())
                || (a == b && a.is_sign_negative() == b.is_sign_negative())
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            let defined = |map: &Map| map.values().filter(|v| v.is_defined()).count();
            defined(a) == defined(b)
                && a.iter()
                    .filter(|(_, v)| v.is_defined())
                    .all(|(key, v)| b.get(key).is_some_and(|other| same(v, other)))
        }
        _ => left == right,
    }
}

/// Fills a `SparseServerSettings` envelope out for the full schema.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hydrate {
    prompt_suggestions_enabled: Literal,
}

impl Hydrate {
    pub(crate) fn apply(&self, raw: Value) -> Value {
        if raw.get("_tag").as_str() != Some("SparseServerSettings") {
            return raw;
        }
        let Some(sparse) = raw.get("settings").as_object() else {
            return raw;
        };
        // A sparse reply leaves the default out; the full schema would read
        // that as an old server.
        let mut hydrated = Map::new();
        hydrated.insert(
            "promptSuggestionsEnabled".to_owned(),
            self.prompt_suggestions_enabled.0.clone(),
        );
        hydrated.extend(sparse.iter().map(|(k, v)| (k.clone(), v.clone())));
        let overrides = sparse
            .get("projectSettingsOverrides")
            .cloned()
            .unwrap_or(Value::Undefined);
        for (key, record) in legacy_overrides(&overrides) {
            if !hydrated.contains_key(key) && !record.is_empty() {
                hydrated.insert(key.to_owned(), Value::object(record));
            }
        }
        Value::object(hydrated)
    }
}

/// Turns full settings into the envelope that holds what differs from the
/// defaults.
#[derive(Deserialize)]
pub(crate) struct Strip {
    defaults: Literal,
    nested: Vec<String>,
}

impl Strip {
    pub(crate) fn apply(&self, encoded: Value) -> Value {
        if *encoded.get("sparseWire") != Value::Bool(true) {
            return encoded;
        }
        let Value::Object(mut rest) = encoded else {
            return encoded;
        };
        rest.shift_remove("sparseWire");
        let overrides = rest
            .get("projectSettingsOverrides")
            .cloned()
            .unwrap_or(Value::Undefined);
        let derived = legacy_overrides(&overrides);
        let mut sparse = Map::new();
        for (key, value) in rest {
            if !value.is_defined() {
                continue;
            }
            if let Some((_, record)) = derived.iter().find(|(name, _)| *name == key) {
                if !same(&value, &Value::Object(record.clone())) {
                    sparse.insert(key, value);
                }
                continue;
            }
            let default = self.defaults.0.get(&key);
            if let (true, Value::Object(entries), Value::Object(_)) =
                (self.nested.contains(&key), &value, default)
            {
                let nested: Map = entries
                    .iter()
                    .filter(|(sub, v)| v.is_defined() && !same(v, default.get(sub)))
                    .map(|(sub, v)| (sub.clone(), v.clone()))
                    .collect();
                if !nested.is_empty() {
                    sparse.insert(key, Value::Object(nested));
                }
                continue;
            }
            if !same(&value, default) {
                sparse.insert(key, value);
            }
        }
        object([
            ("_tag", Value::text("SparseServerSettings")),
            ("settings", Value::Object(sparse)),
        ])
    }
}
