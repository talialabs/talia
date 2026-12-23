//! The name and options of a model a person added, as the web app's `customModelEditor.logic`
//! reads them out of its entry, checks them and writes them back.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use talia_prims::js;

use crate::provider_models::{Model, Own};

/// An option a driver is known to take, offered ready made.
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    /// On or off; else one of the choices.
    pub toggle: bool,
    /// The stored value, what it is called and whether it is the default one.
    pub choices: &'static [(&'static str, &'static str, bool)],
}

const EFFORT: &[(&str, &str, bool)] = &[
    ("low", "Low", false),
    ("medium", "Medium", true),
    ("high", "High", false),
    ("xhigh", "Extra High", false),
];

const fn select(
    id: &'static str,
    label: &'static str,
    choices: &'static [(&'static str, &'static str, bool)],
) -> Preset {
    Preset {
        id,
        label,
        toggle: false,
        choices,
    }
}

const fn toggle(id: &'static str, label: &'static str) -> Preset {
    Preset {
        id,
        label,
        toggle: true,
        choices: &[],
    }
}

const CODEX: &[Preset] = &[
    select("reasoningEffort", "Reasoning", EFFORT),
    select(
        "serviceTier",
        "Speed",
        &[("default", "Standard", true), ("fast", "Fast", false)],
    ),
];

const CLAUDE: &[Preset] = &[
    select(
        "effort",
        "Reasoning",
        &[
            ("low", "Low", false),
            ("medium", "Medium", false),
            ("high", "High", true),
            ("xhigh", "Extra High", false),
            ("max", "Max", false),
        ],
    ),
    toggle("fastMode", "Fast Mode"),
    toggle("thinking", "Thinking"),
];

const CURSOR: &[Preset] = &[
    select("reasoning", "Reasoning", EFFORT),
    toggle("fastMode", "Fast Mode"),
    toggle("thinking", "Thinking"),
];

const PI: &[Preset] = &[select(
    "thinking",
    "Thinking",
    &[
        ("off", "Off", false),
        ("minimal", "Minimal", false),
        ("low", "Low", false),
        ("medium", "Medium", true),
        ("high", "High", false),
        ("xhigh", "Extra High", false),
        ("max", "Max", false),
    ],
)];

const OPENCODE: &[Preset] = &[
    select("variant", "Reasoning", EFFORT),
    select(
        "agent",
        "Agent",
        &[("build", "Build", true), ("plan", "Plan", false)],
    ),
];

/// What a driver is offered ready made.
#[must_use]
pub fn presets(driver: &str) -> &'static [Preset] {
    match driver {
        "codex" => CODEX,
        "claudeAgent" => CLAUDE,
        "cursor" => CURSOR,
        "pi" => PI,
        "opencode" => OPENCODE,
        _ => &[],
    }
}

/// One of the values an option can take.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub default: bool,
    pub description: Option<String>,
}

/// An option of a model, as it is edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Descriptor {
    pub id: String,
    pub label: String,
    pub toggle: bool,
    /// Kept while the option is a toggle too, so that it is there again as a list.
    pub choices: Vec<Choice>,
    /// Whether a toggle is on to begin with, when that is said.
    pub on: Option<bool>,
    pub description: Option<String>,
}

fn said(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn text(value: &Value) -> String {
    said(value).unwrap_or_default()
}

impl Descriptor {
    #[must_use]
    pub fn of(preset: &Preset) -> Self {
        Self {
            id: preset.id.to_owned(),
            label: preset.label.to_owned(),
            toggle: preset.toggle,
            choices: preset
                .choices
                .iter()
                .map(|(id, label, default)| Choice {
                    id: (*id).to_owned(),
                    label: (*label).to_owned(),
                    default: *default,
                    description: None,
                })
                .collect(),
            on: None,
            description: None,
        }
    }

    /// One out of a model's options. A value that only works by being written into the prompt
    /// is left out: an added model has nothing that says how to write it.
    fn read(one: &Value) -> Self {
        let toggle = one["type"] == "boolean";
        let injected: Vec<&Value> = one["promptInjectedValues"]
            .as_array()
            .map(|all| all.iter().collect())
            .unwrap_or_default();
        let choices: Vec<&Value> = one["options"]
            .as_array()
            .filter(|_| !toggle)
            .into_iter()
            .flatten()
            .filter(|choice| !injected.contains(&&choice["id"]))
            .collect();
        let chosen = choices
            .iter()
            .position(|choice| choice["id"] == one["currentValue"])
            .or_else(|| {
                choices
                    .iter()
                    .position(|choice| choice["isDefault"] == true)
            });
        Self {
            id: text(&one["id"]),
            label: text(&one["label"]),
            toggle,
            choices: choices
                .iter()
                .enumerate()
                .map(|(at, choice)| Choice {
                    id: text(&choice["id"]),
                    label: text(&choice["label"]),
                    default: chosen == Some(at),
                    description: said(&choice["description"]),
                })
                .collect(),
            on: one["currentValue"].as_bool().filter(|_| toggle),
            description: said(&one["description"]),
        }
    }

    fn written(&self) -> Value {
        let id = js::trim(&self.id);
        let mut out = Map::from_iter([
            ("id".to_owned(), id.into()),
            ("label".to_owned(), js::trim(&self.label).into()),
        ]);
        let kind = if self.toggle { "boolean" } else { "select" };
        out.insert("type".to_owned(), kind.into());
        if let Some(description) = &self.description {
            out.insert("description".to_owned(), description.clone().into());
        }
        if self.toggle {
            if let Some(on) = self.on {
                out.insert("currentValue".to_owned(), on.into());
            }
            return out.into();
        }
        let mut current = None;
        let options: Vec<Value> = self
            .choices
            .iter()
            .map(|choice| {
                let id = js::trim(&choice.id);
                let label = js::trim(&choice.label);
                let mut option = Map::from_iter([
                    ("id".to_owned(), id.into()),
                    (
                        "label".to_owned(),
                        if label.is_empty() { id } else { label }.into(),
                    ),
                ]);
                if let Some(description) = &choice.description {
                    option.insert("description".to_owned(), description.clone().into());
                }
                if choice.default {
                    option.insert("isDefault".to_owned(), true.into());
                    current = current.or(Some(id));
                }
                option.into()
            })
            .collect();
        out.insert("options".to_owned(), options.into());
        if let Some(current) = current.filter(|current| !current.is_empty()) {
            out.insert("currentValue".to_owned(), current.into());
        }
        out.into()
    }
}

/// The name and options of a model, as they are edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// Empty when the model is called by its id.
    pub name: String,
    pub descriptors: Vec<Descriptor>,
}

impl Draft {
    #[must_use]
    pub fn of(own: &Own) -> Self {
        let options = own.capabilities()["optionDescriptors"].as_array();
        Self {
            name: if own.name == own.slug {
                String::new()
            } else {
                own.name.clone()
            },
            descriptors: options
                .into_iter()
                .flatten()
                .map(Descriptor::read)
                .collect(),
        }
    }

    /// Why it cannot be saved.
    #[must_use]
    pub fn wrong(&self) -> Option<String> {
        let mut ids = HashSet::new();
        for (at, one) in self.descriptors.iter().enumerate() {
            let position = at + 1;
            let id = js::trim(&one.id);
            if id.is_empty() {
                return Some(format!("Option {position} needs an id."));
            }
            if !ids.insert(id) {
                return Some(format!("Option {position}: id \"{id}\" is used twice."));
            }
            if js::trim(&one.label).is_empty() {
                return Some(format!("Option {position} needs a label."));
            }
            if one.toggle {
                continue;
            }
            if one.choices.is_empty() {
                return Some(format!("Option {position} needs at least one choice."));
            }
            let mut choices = HashSet::new();
            for choice in &one.choices {
                let id = js::trim(&choice.id);
                if id.is_empty() {
                    return Some(format!("Option {position} has a choice without a value."));
                }
                if !choices.insert(id) {
                    return Some(format!("Option {position}: choice \"{id}\" is used twice."));
                }
            }
        }
        None
    }

    /// The model this makes of the one with that id.
    #[must_use]
    pub fn model(&self, slug: &str) -> Own {
        let descriptors: Vec<Value> = self.descriptors.iter().map(Descriptor::written).collect();
        let capabilities =
            (!descriptors.is_empty()).then(|| json!({ "optionDescriptors": descriptors }));
        Own::defined(slug, js::trim(&self.name), capabilities)
    }
}

/// The models whose options can be copied ("Copy from…"): those that came with the provider and
/// have some.
pub fn copyable(models: &[Model]) -> impl Iterator<Item = &Model> {
    models
        .iter()
        .filter(|model| !model.custom && model.descriptors().next().is_some())
}

/// The options of such a model, copied. Claude's choice of a context window only works with ids
/// an added model does not have.
#[must_use]
pub fn copied(model: &Model, driver: &str) -> Vec<Descriptor> {
    model
        .descriptors()
        .filter(|one| driver != "claudeAgent" || one["id"] != "contextWindow")
        .map(Descriptor::read)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_models::{own, set_own};

    fn entry(custom: &Value) -> Map<String, Value> {
        let entry = json!({ "driver": "codex", "config": { "customModels": custom } });
        entry.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn says_what_the_web_app_says() {
        let recorded = include_str!("../tests/upstream/expected/model_editor.json");
        let expected: Value = serde_json::from_str(recorded).unwrap();

        for one in expected["presets"].as_array().unwrap() {
            let driver = one["driver"].as_str().unwrap();
            let ours: Vec<Value> = presets(driver)
                .iter()
                .map(|preset| {
                    let choices: Vec<Value> = preset
                        .choices
                        .iter()
                        .map(|(id, label, default)| json!([id, label, default]))
                        .collect();
                    json!({ "id": preset.id, "label": preset.label, "toggle": preset.toggle,
                        "choices": choices })
                })
                .collect();
            assert_eq!(Value::from(ours), one["presets"], "{driver}");
        }

        for one in expected["edits"].as_array().unwrap() {
            let models = own(&entry(&json!([one["stored"]])));
            let draft = Draft::of(&models[0]);
            assert_eq!(draft.name, one["name"].as_str().unwrap(), "{one}");
            assert_eq!(draft.wrong().map(Value::from), some(&one["wrong"]), "{one}");
            if draft.wrong().is_none() {
                let mut saved = entry(&json!([]));
                set_own(&mut saved, &[draft.model(&models[0].slug)]);
                assert_eq!(saved["config"]["customModels"][0], one["saved"], "{one}");
            }
        }

        for one in expected["checks"].as_array().unwrap() {
            let all = one["descriptors"].as_array().unwrap();
            let draft = Draft {
                name: one["name"].as_str().unwrap().to_owned(),
                descriptors: all.iter().map(typed).collect(),
            };
            assert_eq!(draft.wrong().map(Value::from), some(&one["wrong"]), "{one}");
            if draft.wrong().is_none() {
                let mut saved = entry(&json!([]));
                set_own(&mut saved, &[draft.model("typed")]);
                assert_eq!(saved["config"]["customModels"][0], one["saved"], "{one}");
            }
        }

        for one in expected["copies"].as_array().unwrap() {
            let reported = json!({ "slug": "built", "name": "Built", "isCustom": false,
                "capabilities": one["capabilities"] });
            let model = Model::read(&reported).unwrap();
            let draft = Draft {
                name: String::new(),
                descriptors: copied(&model, one["driver"].as_str().unwrap()),
            };
            let mut saved = entry(&json!([]));
            set_own(&mut saved, &[draft.model("copy")]);
            assert_eq!(saved["config"]["customModels"][0], one["saved"], "{one}");
        }
    }

    fn some(value: &Value) -> Option<Value> {
        (!value.is_null()).then(|| value.clone())
    }

    /// A descriptor as a person's typing leaves it.
    fn typed(one: &Value) -> Descriptor {
        let choices = one["choices"].as_array().into_iter().flatten();
        Descriptor {
            id: text(&one["id"]),
            label: text(&one["label"]),
            toggle: one["type"] == "boolean",
            choices: choices
                .map(|choice| Choice {
                    id: text(&choice["id"]),
                    label: text(&choice["label"]),
                    default: choice["isDefault"] == true,
                    description: said(&choice["description"]),
                })
                .collect(),
            on: one["currentBooleanValue"].as_bool(),
            description: said(&one["description"]),
        }
    }
}
