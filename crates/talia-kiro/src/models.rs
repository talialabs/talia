//! The models and agents an instance offers: what `kiro-cli chat
//! --list-models` and `_kiro/config/template` say of the account
//! (`packages/provider-kiro/src/server/status.ts`).

use serde::Deserialize;
use serde_json::{Value, json};
use talia_acp_registry::snapshot::with_custom;
use talia_prims::js::trim;

/// The slug of "Kiro default", which is also the id Kiro documents for it.
pub const DEFAULT: &str = "default";
/// What "Kiro default" is when no list says.
pub const FALLBACK_DEFAULT: &str = "auto";
/// The option the agent picker is stored under, and Kiro's own for it.
pub const AGENT_OPTION: &str = "mode";

fn no_options() -> Value {
    json!({"optionDescriptors": []})
}

/// The reasoning levels of a model and its default one, as Kiro 2.32.0
/// advertises them; `--list-models` names none.
fn efforts(model: &str) -> Option<(&'static [&'static str], &'static str)> {
    const CLAUDE: &[&str] = &["low", "medium", "high", "xhigh", "max"];
    const CLAUDE_4_6: &[&str] = &["low", "medium", "high", "max"];
    const GPT_5_6: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];
    const KIMI_K3: &[&str] = &["low", "high", "max"];
    Some(match model {
        "claude-fable-5.1" | "claude-opus-5" | "claude-opus-4.8" | "claude-sonnet-5.5"
        | "claude-sonnet-5" => (CLAUDE, "high"),
        "claude-opus-5.5" => (CLAUDE, "medium"),
        "claude-opus-4.7" => (CLAUDE, "xhigh"),
        "claude-opus-4.6" | "claude-sonnet-4.6" => (CLAUDE_4_6, "high"),
        "gpt-5.6-sol" | "gpt-5.6-terra" | "gpt-5.6-luna" => (GPT_5_6, "high"),
        "kimi-k3" => (KIMI_K3, "max"),
        _ => return None,
    })
}

fn label(level: &str) -> &str {
    match level {
        "none" => "None",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        other => other,
    }
}

fn capabilities(model: &str) -> Value {
    let Some((levels, default)) = efforts(model) else {
        return no_options();
    };
    let options: Vec<Value> = levels
        .iter()
        .map(|level| {
            let mut option = json!({"id": level, "label": label(level)});
            if *level == default {
                option["isDefault"] = json!(true);
            }
            option
        })
        .collect();
    json!({"optionDescriptors": [{
        "id": "reasoningEffort",
        "label": "Reasoning",
        "type": "select",
        "options": options,
        "currentValue": default,
    }]})
}

/// What is offered before, or without, a list from Kiro.
#[must_use]
pub fn built_in() -> Vec<Value> {
    vec![json!({
        "slug": DEFAULT,
        "name": "Kiro default",
        "isCustom": false,
        "capabilities": no_options(),
    })]
}

#[derive(Deserialize)]
struct Listed {
    model_id: String,
    model_name: Option<String>,
}

#[derive(Deserialize)]
struct List {
    models: Vec<Listed>,
    default_model: Option<String>,
}

/// The models of `--list-models --format json`, or `None` when it cannot be
/// read. The default one keeps its name and takes the slug `default`.
#[must_use]
pub fn listed(output: &str) -> Option<Vec<Value>> {
    let list: List = serde_json::from_str(trim(output)).ok()?;
    if list.models.is_empty() {
        return None;
    }
    let default_id = list.default_model.as_deref().unwrap_or(FALLBACK_DEFAULT);
    let at = list.models.iter().position(|it| it.model_id == default_id);
    let name = |model: &Listed| {
        let name = model.model_name.clone();
        name.unwrap_or_else(|| model.model_id.clone())
    };
    // A new session on the default gets no model write, so Kiro never offers
    // its effort option and a level could not be applied.
    let default = json!({
        "slug": DEFAULT,
        "name": at.map_or_else(|| "Kiro default".to_owned(), |at| name(&list.models[at])),
        "aliases": [default_id],
        "isCustom": false,
        "isDefault": true,
        "capabilities": no_options(),
    });
    let mut models: Vec<Value> = list
        .models
        .iter()
        .enumerate()
        .map(|(index, model)| match at {
            Some(at) if at == index => default.clone(),
            _ => json!({
                "slug": model.model_id,
                "name": name(model),
                "isCustom": false,
                "capabilities": capabilities(&model.model_id),
            }),
        })
        .collect();
    // New threads select "default", so it is listed even when Kiro leaves its
    // default out.
    if at.is_none() {
        models.insert(0, default);
    }
    Some(models)
}

#[derive(Deserialize)]
struct Choice {
    value: String,
    name: String,
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Option_ {
    id: String,
    r#type: String,
    current_value: Option<Value>,
    options: Option<Vec<Choice>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Template {
    config_options: Vec<Option_>,
}

/// The agent picker, from the answer to `_kiro/config/template`. One agent is
/// nothing to choose between.
#[must_use]
pub fn agents(template: &Value) -> Option<Value> {
    let template = Template::deserialize(template).ok()?;
    let mode = template
        .config_options
        .iter()
        .find(|option| option.id == AGENT_OPTION && option.r#type == "select")?;
    let default = mode.current_value.as_ref().and_then(Value::as_str);
    let choices: Vec<Value> = mode
        .options
        .iter()
        .flatten()
        .filter_map(|choice| {
            let id = trim(&choice.value);
            if id.is_empty() {
                return None;
            }
            let name = trim(&choice.name);
            let mut shown = json!({"id": id, "label": if name.is_empty() { id } else { name }});
            let description = choice.description.as_deref().map(trim);
            if let Some(description) = description.filter(|it| !it.is_empty()) {
                shown["description"] = json!(description);
            }
            if default == Some(id) {
                shown["isDefault"] = json!(true);
            }
            Some(shown)
        })
        .collect();
    if choices.len() < 2 {
        return None;
    }
    let marked = choices.iter().any(|choice| choice["isDefault"] == true);
    let mut descriptor = json!({
        "id": AGENT_OPTION,
        "label": "Agent",
        "type": "select",
        "options": choices,
    });
    if let Some(default) = default
        && marked
    {
        descriptor["currentValue"] = json!(default);
    }
    Some(descriptor)
}

/// The instance's models: what Kiro listed, the settings' own, and on each the
/// agent picker, which the composer reads per model.
#[must_use]
pub fn offered(listed: Vec<Value>, custom: &[Value], agents: Option<&Value>) -> Vec<Value> {
    let mut models = with_custom(listed, custom, &no_options());
    if let Some(agents) = agents {
        for model in &mut models {
            // A model of the settings' own may say anything here.
            if !model["capabilities"].is_object() {
                model["capabilities"] = no_options();
            }
            let descriptors = &mut model["capabilities"]["optionDescriptors"];
            if !descriptors.is_array() {
                *descriptors = json!([]);
            }
            if let Some(list) = descriptors.as_array_mut()
                && !list.iter().any(|it| it["id"] == agents["id"])
            {
                list.push(agents.clone());
            }
        }
    }
    models
}

/// Kiro's own id for "Kiro default": the alias the list gave it.
#[must_use]
pub fn default_id(models: &[Value]) -> String {
    let default = models.iter().find(|model| model["slug"] == DEFAULT);
    let alias = default.and_then(|model| model["aliases"][0].as_str());
    alias.unwrap_or(FALLBACK_DEFAULT).to_owned()
}
