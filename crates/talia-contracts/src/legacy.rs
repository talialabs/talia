//! Where upstream's decoder does more than read its own wire form: values from
//! older builds that it rewrites on the way in.
//!
//! Each function here mirrors one transformation in `packages/contracts/src`.
//! The generated `Deserialize` of the types that need one calls it on the JSON
//! before reading the fields. After reading, a value holds what upstream would
//! write for it.

use std::ops::{Deref, DerefMut};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

use crate::ProviderOptionSelection;
use crate::strings::js_trim;

/// Upstream `ProviderOptionSelections` (`model.ts`): a list of selections. The
/// legacy object form `{ "<id>": value }` reads as the list it stands for;
/// entries that are neither a boolean nor a non-blank string are left out.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(transparent)]
pub struct ProviderOptionSelections(pub Vec<ProviderOptionSelection>);

impl Deref for ProviderOptionSelections {
    type Target = Vec<ProviderOptionSelection>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for ProviderOptionSelections {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<Vec<ProviderOptionSelection>> for ProviderOptionSelections {
    fn from(value: Vec<ProviderOptionSelection>) -> Self {
        Self(value)
    }
}

impl<'de> Deserialize<'de> for ProviderOptionSelections {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = match Value::deserialize(deserializer)? {
            Value::Object(record) => Value::Array(
                record
                    .into_iter()
                    .filter_map(|(id, value)| {
                        let id = js_trim(&id);
                        let value = match value {
                            Value::Bool(value) => Value::Bool(value),
                            Value::String(text) if !js_trim(&text).is_empty() => {
                                Value::String(js_trim(&text).to_owned())
                            }
                            _ => return None,
                        };
                        (!id.is_empty()).then(|| json!({ "id": id, "value": value }))
                    })
                    .collect(),
            ),
            other => other,
        };
        Vec::deserialize(value).map(Self).map_err(D::Error::custom)
    }
}

/// `ModelSelection` (`modelSelection.ts`): an old `provider` stands in for a
/// missing `instanceId`, and a null `options` is no key.
pub(crate) fn model_selection(value: &mut Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    if !object.contains_key("instanceId")
        && let Some(provider @ Value::String(_)) = object.get("provider")
    {
        let provider = provider.clone();
        object.insert("instanceId".to_owned(), provider);
    }
    if object.get("options").is_some_and(Value::is_null) {
        object.shift_remove("options");
    }
}

/// `ReceivedProjectIcon` (`project.ts`): a lucide icon that carries a monogram
/// is the monogram, and a kind this build does not know is no icon.
pub(crate) fn project_icon(owner: &mut Value) {
    let Some(icon) = owner.get_mut("projectIcon") else {
        return;
    };
    match icon.get("kind").and_then(Value::as_str) {
        Some("lucide") => {
            let text = ["monogramText", "monogram"]
                .iter()
                .find_map(|key| icon.get(*key).filter(|text| !text.is_null()));
            if let Some(text) = text {
                *icon = json!({ "kind": "monogram", "text": text, "color": icon.get("color") });
            } else if let Some(object) = icon.as_object_mut() {
                object.shift_remove("monogramText");
                object.shift_remove("monogram");
            }
        }
        Some("emoji" | "monogram") => {}
        Some(_) => *icon = Value::Null,
        None => {}
    }
}

/// The largest file older peers accept (`PROVIDER_SEND_TURN_MAX_FILE_BYTES`).
pub(crate) const MAX_WIRE_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// `ChatFileAttachment` (`chatAttachment.ts`): a larger file travels with
/// `sizeBytes` held at the old cap and its real size in `fullSizeBytes`.
pub(crate) fn file_attachment(value: &mut Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    if let Some(full) = object.shift_remove("fullSizeBytes")
        && !full.is_null()
    {
        object.insert("sizeBytes".to_owned(), full);
    }
}

/// `OrchestrationV2NotificationSource` (`orchestrationV2.ts`): `command` and
/// `subagent` are written in their older spellings, and a kind this build does
/// not know is `background_task`.
pub(crate) fn notification_source(value: &mut Value) {
    let Some(object) = value.as_object() else {
        return;
    };
    match object.get("kind").and_then(Value::as_str) {
        Some("command") => *value = json!({ "kind": "background_command" }),
        Some("subagent") => {
            let mut encoded = Map::new();
            encoded.insert("kind".to_owned(), json!("background_task"));
            encoded.insert("work".to_owned(), json!("subagent"));
            if let Some(child) = object.get("childThreadId").filter(|child| !child.is_null()) {
                encoded.insert("childThreadId".to_owned(), child.clone());
            }
            *value = Value::Object(encoded);
        }
        Some("background_task") => {
            if object.get("work").and_then(Value::as_str) == Some("subagent")
                && object.get("childThreadId").is_some_and(Value::is_null)
                && let Some(object) = value.as_object_mut()
            {
                object.shift_remove("childThreadId");
            }
        }
        Some("delegated_task" | "background_command" | "monitor" | "system") => {}
        Some(_) => *value = json!({ "kind": "background_task" }),
        None => {
            if object.get("kind").is_none_or(Value::is_null) {
                *value = json!({ "kind": "background_task" });
            }
        }
    }
}

/// `OrchestrationV2PendingBackgroundTask` (`orchestrationV2.ts`): a kind this
/// build does not know is `background_task`, keeping only what names the task.
pub(crate) fn pending_background_task(value: &mut Value) {
    let Some(object) = value.as_object() else {
        return;
    };
    match object.get("kind") {
        Some(Value::String(kind))
            if matches!(
                kind.as_str(),
                "subagent" | "command" | "monitor" | "background_task"
            ) => {}
        Some(Value::String(_) | Value::Null) | None => {
            let mut kept: Map<String, Value> = ["taskId", "runId", "description", "parentTaskId"]
                .iter()
                .filter_map(|key| {
                    let found = object.get(*key).filter(|found| !found.is_null())?;
                    Some(((*key).to_owned(), found.clone()))
                })
                .collect();
            kept.insert("kind".to_owned(), json!("background_task"));
            *value = Value::Object(kept);
        }
        Some(_) => {}
    }
}

/// `SourceControlWritingStyleSetting` (`settings.ts`): an old plain string is the
/// custom instructions.
pub(crate) fn writing_style(value: &mut Value) {
    if let Value::String(text) = value {
        let text = js_trim(text);
        let mode = if text.is_empty() {
            "repo_conventions"
        } else {
            "custom"
        };
        *value = json!({
            "mode": mode,
            "customInstructions": text,
            "followChangeRequestTemplates": true,
        });
    }
}
