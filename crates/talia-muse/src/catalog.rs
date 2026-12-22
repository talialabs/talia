//! The models of an account and how hard each thinks (`modelCatalog.ts`).

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Value, json};

/// The model a selection names when it leaves the choice to Muse.
pub const DEFAULT_MODEL: &str = "default";

const FALLBACK_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const FALLBACK_DEFAULT_EFFORT: &str = "high";

fn effort_label(tier: &str) -> Option<&'static str> {
    Some(match tier {
        "none" => "None",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        "ultra" => "Ultra",
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Variants {
    Listed(Vec<String>),
    Word(serde::de::IgnoredAny),
}

#[derive(Debug, Deserialize)]
struct Variant {
    tier: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Efforts {
    variants: Option<Variants>,
    default_reasoning_effort: Option<String>,
    reasoning_effort_variants: Option<Vec<Variant>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    model_id: String,
    display_label: String,
    provider_id: String,
    is_default: bool,
    #[serde(flatten)]
    efforts: Efforts,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    provider_id: String,
    models: Vec<Entry>,
}

fn capabilities_of(efforts: &Efforts) -> Value {
    let (listed, preferred): (Vec<&str>, Option<&str>) = match &efforts.variants {
        Some(Variants::Listed(listed)) => (
            listed.iter().map(String::as_str).collect(),
            efforts.default_reasoning_effort.as_deref(),
        ),
        _ => (FALLBACK_EFFORTS.to_vec(), Some(FALLBACK_DEFAULT_EFFORT)),
    };
    let known: Vec<(&str, &str)> = listed
        .into_iter()
        .filter_map(|tier| Some((tier, effort_label(tier)?)))
        .collect();
    let default = known
        .iter()
        .find(|(tier, _)| Some(*tier) == preferred)
        .or_else(|| known.first())
        .map(|(tier, _)| *tier);
    let Some(default) = default else {
        return json!({ "optionDescriptors": [] });
    };
    let options: Vec<Value> = known
        .iter()
        .map(|(tier, label)| {
            let mut option = json!({ "id": tier, "label": label });
            if *tier == default {
                option["isDefault"] = true.into();
            }
            let description = efforts
                .reasoning_effort_variants
                .iter()
                .flatten()
                .find(|variant| variant.tier == *tier)
                .and_then(|variant| variant.description.as_deref())
                .filter(|it| !it.is_empty());
            if let Some(description) = description {
                option["description"] = description.into();
            }
            option
        })
        .collect();
    json!({
        "optionDescriptors": [{
            "id": "reasoningEffort",
            "label": "Reasoning",
            "type": "select",
            "currentValue": default,
            "options": options,
        }],
    })
}

/// `museModelCapabilities` of a model nothing is known of.
pub fn fallback_capabilities() -> Value {
    capabilities_of(&Efforts::default())
}

/// `label` as `muse-spark-1` reads better as "Muse Spark 1".
fn name(label: &str, id: &str) -> String {
    if label != id || !label.starts_with("muse-") {
        return label.to_owned();
    }
    let mut after_word = false;
    label
        .chars()
        .map(|it| {
            let it = if it == '-' { ' ' } else { it };
            let start = !after_word && it.is_ascii_lowercase();
            after_word = it.is_ascii_alphanumeric() || it == '_';
            if start { it.to_ascii_uppercase() } else { it }
        })
        .collect()
}

/// The models of a `model/list` answer (`discoverMuseModels`).
pub fn models(result: &Value) -> Result<Vec<Value>, String> {
    let list = List::deserialize(result).map_err(|error| error.to_string())?;
    if list.provider_id != "meta" {
        return Err("Muse returned a catalog for another provider.".to_owned());
    }
    if list.models.iter().any(|model| model.model_id.is_empty()) {
        return Err("a model without an id".to_owned());
    }
    let mut seen = HashSet::new();
    let models = list
        .models
        .iter()
        .filter(|model| model.provider_id == "meta" && seen.insert(model.model_id.clone()))
        .map(|model| {
            let label = talia_prims::js::trim(&model.display_label);
            let label = if label.is_empty() {
                &model.model_id
            } else {
                label
            };
            json!({
                "slug": model.model_id,
                "name": name(label, &model.model_id),
                "isCustom": false,
                "isDefault": model.is_default,
                "capabilities": capabilities_of(&model.efforts),
            })
        })
        .collect();
    Ok(models)
}

/// The model a turn runs with: the one selected, or the catalog's default when
/// the selection leaves it to Muse. `None`: Muse chooses.
pub fn resolve_model(models: &[Value], selected: &str) -> Option<String> {
    if selected != DEFAULT_MODEL {
        return Some(selected.to_owned());
    }
    models
        .iter()
        .find(|model| model["isDefault"] == true && model["isCustom"] != true)
        .and_then(|model| model["slug"].as_str())
        .map(str::to_owned)
}

/// `resolveMuseReasoningEffort`: the selected effort where the model has it,
/// else the model's own.
pub fn resolve_effort(capabilities: &Value, selected: Option<&str>) -> Option<String> {
    let descriptor = capabilities["optionDescriptors"]
        .as_array()?
        .iter()
        .find(|it| it["id"] == "reasoningEffort" && it["type"] == "select")?;
    let options = descriptor["options"].as_array()?;
    let offered = |wanted: &str| options.iter().any(|it| it["id"] == wanted);
    selected
        .map(talia_prims::js::trim)
        .filter(|it| offered(it))
        .or_else(|| descriptor["currentValue"].as_str().filter(|it| offered(it)))
        .map(str::to_owned)
}
