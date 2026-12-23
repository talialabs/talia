//! What OpenCode lists, as the provider list shows it (`status.ts`): the models
//! of the connected providers, the skills and the slash commands.

use std::collections::HashMap;

use serde_json::{Value, json};
use talia_prims::collate::locale_compare;
use talia_prims::datetime::DateTimeUtc;
use talia_prims::js;

/// `DEFAULT_VARIANT_CHOICE_ID`: the choice that sends no variant.
pub(crate) const DEFAULT_VARIANT: &str = "t3:default";

fn text(value: &Value) -> Option<String> {
    let text = js::trim(value.as_str()?);
    (!text.is_empty()).then(|| text.to_owned())
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// `titleCaseSlug`.
fn title_case(value: &str) -> String {
    let segments = value.split(['-', '_', '/']).filter(|part| !part.is_empty());
    let segments = segments.map(|part| {
        let mut chars = part.chars();
        let first = chars
            .next()
            .map(|first| js::to_upper_case(&first.to_string()));
        first.unwrap_or_default() + chars.as_str()
    });
    segments.collect::<Vec<_>>().join(" ")
}

/// `inferDefaultVariant`.
fn default_variant<'a>(provider: &str, variants: &[&'a str]) -> Option<&'a str> {
    let find = |wanted: &str| variants.iter().copied().find(|it| *it == wanted);
    if let [only] = variants {
        return Some(only);
    }
    if provider == "anthropic" || provider.starts_with("google") {
        return find("high");
    }
    if matches!(provider, "openai" | "opencode" | "opencode-go") {
        return find("medium").or_else(|| find("high"));
    }
    None
}

/// `openCodeVariantDescriptors`: the reasoning choice of a model with variants.
pub(crate) fn variant_descriptor(provider: &str, variants: &[&str]) -> Option<Value> {
    if variants.is_empty() {
        return None;
    }
    let inferred = default_variant(provider, variants);
    let mut options = vec![json!({ "id": DEFAULT_VARIANT, "label": "Default" })];
    options.extend(variants.iter().map(|id| {
        let label = match *id {
            "xhigh" => "Extra High".to_owned(),
            id => title_case(id),
        };
        let mut option = json!({ "id": id, "label": label });
        if inferred == Some(*id) {
            option["isDefault"] = true.into();
        }
        option
    }));
    Some(json!({
        "id": "variant",
        "label": "Reasoning",
        "type": "select",
        "options": options,
        "currentValue": DEFAULT_VARIANT,
    }))
}

/// `openCodeCapabilitiesForModel`.
fn capabilities(provider: &str, model: &Value, agents: &Value) -> Value {
    let variants: Vec<&str> = model["variants"]
        .as_object()
        .map(|variants| variants.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let mut descriptors: Vec<Value> = variant_descriptor(provider, &variants)
        .into_iter()
        .collect();
    let primary: Vec<&str> = list(agents)
        .iter()
        .filter(|agent| {
            agent["hidden"] != true && matches!(agent["mode"].as_str(), Some("primary" | "all"))
        })
        .filter_map(|agent| agent["name"].as_str())
        .collect();
    let default = primary
        .iter()
        .find(|name| **name == "build")
        .or_else(|| primary.first())
        .copied();
    if !primary.is_empty() {
        let options: Vec<Value> = primary
            .iter()
            .map(|name| {
                let mut option = json!({ "id": name, "label": title_case(name) });
                if default == Some(*name) {
                    option["isDefault"] = true.into();
                }
                option
            })
            .collect();
        let mut agent = json!({
            "id": "agent",
            "label": "Agent",
            "type": "select",
            "options": options,
        });
        if let Some(default) = default.filter(|name| !name.is_empty()) {
            agent["currentValue"] = default.into();
        }
        descriptors.push(agent);
    }
    json!({ "optionDescriptors": descriptors })
}

/// `DEFAULT_OPENCODE_MODEL_CAPABILITIES`: what a custom model offers.
fn default_capabilities() -> Value {
    json!({ "optionDescriptors": [
        {
            "id": "variant",
            "label": "Reasoning",
            "type": "select",
            "options": [
                { "id": "low", "label": "Low" },
                { "id": "medium", "label": "Medium", "isDefault": true },
                { "id": "high", "label": "High" },
                { "id": "xhigh", "label": "Extra High" },
            ],
            "currentValue": "medium",
        },
        {
            "id": "agent",
            "label": "Agent",
            "type": "select",
            "options": [
                { "id": "build", "label": "Build", "isDefault": true },
                { "id": "plan", "label": "Plan" },
            ],
            "currentValue": "build",
        },
    ] })
}

/// `releaseLine`: an id without its version numbers, sizes such as `70b` kept.
pub(crate) fn release_line(id: &str) -> String {
    regex!(SIZE, r"^[0-9]+(\.[0-9]+)?[bm]$");
    regex!(NUMBER, r"[0-9.]+");
    let lower = js::to_lower_case(id);
    let tokens = lower.split(['-', '_']).map(|token| {
        if SIZE.is_match(token) {
            token.to_owned()
        } else {
            NUMBER.replace_all(token, "").into_owned()
        }
    });
    tokens.collect()
}

/// Input and output price.
pub(crate) type Price = Option<(f64, f64)>;

pub(crate) struct Release {
    pub model: Value,
    /// Provider and family.
    pub family: Option<String>,
    pub released: Option<i64>,
    pub deprecated: bool,
    pub line: String,
    pub price: Price,
}

/// `markOpenCodeLegacy`: deprecated, or replaced by a newer release of its
/// line or price.
pub(crate) fn mark_legacy(entries: Vec<Release>) -> Vec<Value> {
    let mut active: HashMap<String, Vec<(i64, String, Price)>> = HashMap::new();
    for entry in &entries {
        if let (Some(family), Some(released), false) =
            (&entry.family, entry.released, entry.deprecated)
        {
            let releases = active.entry(family.clone()).or_default();
            releases.push((released, entry.line.clone(), entry.price));
        }
    }
    entries
        .into_iter()
        .map(|entry| {
            let newer = entry.family.as_ref().zip(entry.released);
            let superseded = newer.is_some_and(|(family, released)| {
                active.get(family).is_some_and(|releases| {
                    releases.iter().any(|(other, line, price)| {
                        *other > released
                            && (*line == entry.line
                                || (entry.price.is_some() && *price == entry.price))
                    })
                })
            });
            let mut model = entry.model;
            if entry.deprecated || superseded {
                model["isLegacy"] = true.into();
            }
            model
        })
        .collect()
}

/// `flattenOpenCodeModels`: every model of every connected provider.
pub(crate) fn models(providers: &Value, agents: &Value) -> Vec<Value> {
    let connected = list(&providers["connected"]);
    let mut entries = Vec::new();
    for provider in list(&providers["all"]) {
        let Some(id) = provider["id"].as_str() else {
            continue;
        };
        if !connected.iter().any(|it| it == id) {
            continue;
        }
        let Some(listed) = provider["models"].as_object() else {
            continue;
        };
        for model in listed.values() {
            let Some(name) = text(&model["name"]) else {
                continue;
            };
            let model_id = model["id"].as_str().unwrap_or_default();
            let mut out = json!({ "slug": format!("{id}/{model_id}"), "name": name });
            if let Some(sub) = text(&provider["name"]) {
                out["subProvider"] = sub.into();
            }
            out["isCustom"] = false.into();
            out["capabilities"] = capabilities(id, model, agents);
            let family = model["family"].as_str().filter(|family| !family.is_empty());
            let cost = &model["cost"];
            entries.push(Release {
                model: out,
                family: family.map(|family| format!("{id}/{family}")),
                released: model["release_date"]
                    .as_str()
                    .and_then(DateTimeUtc::parse)
                    .map(DateTimeUtc::millis),
                deprecated: model["status"] == "deprecated",
                line: release_line(model_id),
                price: cost["input"].as_f64().zip(cost["output"].as_f64()),
            });
        }
    }
    by_name(mark_legacy(entries))
}

/// The list's order.
pub(crate) fn by_name(mut models: Vec<Value>) -> Vec<Value> {
    models.sort_by(|left, right| {
        let name = |model: &Value| model["name"].as_str().unwrap_or_default().to_owned();
        locale_compare(&name(left), &name(right))
    });
    models
}

/// `providerModelsFromSettings`: the user's own models after OpenCode's.
pub(crate) fn with_custom(mut models: Vec<Value>, custom: &[Value]) -> Vec<Value> {
    for entry in custom {
        let Some(slug) = text(entry).or_else(|| text(&entry["slug"])) else {
            continue;
        };
        let name = text(&entry["name"]).unwrap_or_else(|| slug.clone());
        if let Some(model) = models.iter_mut().find(|it| it["slug"] == slug.as_str()) {
            if name != slug {
                model["name"] = name.into();
                if let Some(fields) = model.as_object_mut() {
                    fields.shift_remove("shortName");
                }
            }
            continue;
        }
        let own = &entry["capabilities"];
        models.push(json!({
            "slug": slug,
            "name": name,
            "isCustom": true,
            "capabilities": if own.is_null() { default_capabilities() } else { own.clone() },
        }));
    }
    models
}

/// `openCodeSkillsToServerProviderSkills`.
pub(crate) fn skills(listed: &Value) -> Vec<Value> {
    let mut skills: Vec<(String, Value)> = list(listed)
        .iter()
        .filter_map(|skill| {
            let name = text(&skill["name"])?;
            let path = text(&skill["location"])?;
            let mut out = json!({ "name": name, "path": path, "enabled": true });
            if let Some(description) = text(&skill["description"]) {
                out["description"] = description.clone().into();
                out["shortDescription"] = description.into();
            }
            Some((name, out))
        })
        .collect();
    skills.sort_by(|left, right| locale_compare(&left.0, &right.0));
    skills.into_iter().map(|(_, skill)| skill).collect()
}

/// `openCodeCommandsToServerProviderSlashCommands`.
pub(crate) fn commands(listed: &Value) -> Vec<Value> {
    let compact = "compact";
    let mut names = vec![compact.to_owned()];
    let mut out = vec![json!({
        "name": compact,
        "description": "Summarize the conversation and reduce context usage",
    })];
    for command in list(listed) {
        let Some(name) = text(&command["name"]) else {
            continue;
        };
        if names.contains(&name) || command["source"] == "skill" {
            continue;
        }
        names.push(name.clone());
        let mut entry = json!({ "name": name });
        if let Some(description) = text(&command["description"]) {
            entry["description"] = description.into();
        }
        let hints = list(&command["hints"]).iter().filter_map(Value::as_str);
        let hint = hints.collect::<Vec<_>>().join(" ");
        if !js::trim(&hint).is_empty() {
            entry["input"] = json!({ "hint": js::trim(&hint) });
        }
        out.push(entry);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against what upstream makes of the same lists (`tests/oracle`).
    #[test]
    fn upstream_lists_the_same() {
        let fixture: Value = serde_json::from_str(include_str!("../tests/fixtures/catalog.json"))
            .expect("generated");
        for case in list(&fixture["models"]) {
            let found = models(&fixture["providers"], &case["agents"]);
            let found = Value::Array(with_custom(found, list(&case["custom"])));
            assert_eq!(
                talia_json::stringify(&found),
                talia_json::stringify(&case["expected"]),
                "agents {} custom {}",
                case["agents"],
                case["custom"]
            );
        }
        let found = Value::Array(skills(&fixture["skills"]["input"]));
        assert_eq!(found, fixture["skills"]["expected"]);
        let found = Value::Array(commands(&fixture["commands"]["input"]));
        assert_eq!(found, fixture["commands"]["expected"]);
    }
}
