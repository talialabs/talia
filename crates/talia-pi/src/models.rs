//! What Pi says of its models (`modelCapabilities.ts`, `status.ts`): the
//! thinking levels and service tiers each takes.

use std::collections::HashSet;

use serde_json::{Value, json};
use talia_prims::js;

use crate::rpc::RpcError;

/// Inherits Pi's own default model without calling `set_model`.
pub const INHERIT: &str = "default";

pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

const THINKING_LABELS: [&str; 7] = [
    "Off",
    "Minimal",
    "Low",
    "Medium",
    "High",
    "Extra High",
    "Max",
];

/// Anthropic models with a fast mode; Pi's catalog lists no tiers for them.
const FAST_MODE_MODELS: [&str; 3] = ["claude-fable-5-2", "claude-mythos-5-2", "claude-opus-5-5"];

/// Selecting Standard sends no `service_tier`.
pub const STANDARD_TIER: &str = "default";

/// `recordString` of `rpc.ts`.
pub fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `piModelCapabilities`.
pub fn capabilities(model: &Value, default_level: Option<&str>) -> Value {
    let descriptors: Vec<Value> = [thinking(model, default_level), service_tier(model)]
        .into_iter()
        .flatten()
        .collect();
    json!({ "optionDescriptors": descriptors })
}

pub fn no_capabilities() -> Value {
    json!({ "optionDescriptors": [] })
}

fn levels(model: &Value) -> Vec<usize> {
    if model["reasoning"] != true {
        return Vec::new();
    }
    let map = model["thinkingLevelMap"].as_object();
    THINKING_LEVELS
        .iter()
        .enumerate()
        .filter(|(_, level)| {
            let mapped = map.and_then(|map| map.get(**level));
            if mapped.is_some_and(Value::is_null) {
                return false;
            }
            // Only a model that names them takes the two highest.
            !matches!(**level, "xhigh" | "max") || mapped.is_some()
        })
        .map(|(index, _)| index)
        .collect()
}

/// The offered level nearest to what Pi has set, the next higher first.
fn clamp(wanted: Option<&str>, offered: &[usize]) -> Option<usize> {
    let wanted = THINKING_LEVELS.iter().position(|it| Some(*it) == wanted)?;
    offered
        .iter()
        .find(|it| **it >= wanted)
        .or_else(|| offered.iter().rev().find(|it| **it < wanted))
        .or_else(|| offered.first())
        .copied()
}

fn thinking(model: &Value, default_level: Option<&str>) -> Option<Value> {
    let offered = levels(model);
    if offered.is_empty() {
        return None;
    }
    let chosen = clamp(default_level, &offered);
    let options: Vec<Value> = offered
        .iter()
        .map(|&index| {
            let mut option = json!({
                "id": THINKING_LEVELS[index],
                "label": THINKING_LABELS[index],
            });
            if Some(index) == chosen {
                option["isDefault"] = true.into();
            }
            option
        })
        .collect();
    Some(json!({
        "id": "thinking",
        "label": "Thinking",
        "type": "select",
        "options": options,
    }))
}

fn service_tier(model: &Value) -> Option<Value> {
    let fast = json!([{ "id": "fast", "name": "Fast" }]);
    let tiers = match model.get("serviceTiers") {
        Some(tiers) if !tiers.is_null() => tiers,
        _ if model["api"] == "anthropic-messages"
            && text(model, "id").is_some_and(|id| FAST_MODE_MODELS.contains(&id)) =>
        {
            &fast
        }
        _ => return None,
    };
    let mut seen = HashSet::from([STANDARD_TIER.to_owned()]);
    let mut options = vec![json!({ "id": STANDARD_TIER, "label": "Standard", "isDefault": true })];
    for tier in tiers.as_array()? {
        let Some(id) = text(tier, "id").filter(|id| !js::trim(id).is_empty()) else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let name = text(tier, "name").filter(|name| !js::trim(name).is_empty());
        let mut option = json!({ "id": id, "label": name.unwrap_or(id) });
        if let Some(description) =
            text(tier, "description").filter(|text| !js::trim(text).is_empty())
        {
            option["description"] = description.into();
        }
        options.push(option);
    }
    (options.len() > 1).then(|| {
        json!({
            "id": "serviceTier",
            "label": "Service Tier",
            "type": "select",
            "options": options,
            "currentValue": STANDARD_TIER,
        })
    })
}

/// `parseDiscoveredModels`: `listed` is `get_available_models`, `state` is
/// `get_state`.
pub fn discovered(listed: &Value, state: &Value) -> Result<Vec<Value>, RpcError> {
    let invalid = |detail| RpcError::new("get_available_models", detail);
    let models = listed["models"]
        .as_array()
        .ok_or_else(|| invalid("Invalid model inventory"))?;
    let active = &state["model"];
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for model in models {
        let named = |key| text(model, key).filter(|it| !js::trim(it).is_empty());
        let (Some(provider), Some(id)) = (named("provider"), named("id")) else {
            return Err(invalid("Invalid model identity"));
        };
        let slug = format!("{provider}/{id}");
        if !seen.insert(slug.clone()) {
            continue;
        }
        let is_active =
            text(active, "provider") == Some(provider) && text(active, "id") == Some(id);
        let level = is_active.then(|| text(state, "thinkingLevel")).flatten();
        found.push(json!({
            "slug": slug,
            "name": text(model, "name").unwrap_or(&slug),
            "subProvider": provider,
            "isCustom": false,
            "capabilities": capabilities(model, level),
        }));
    }
    Ok(found)
}

/// The `{provider, id}` behind a slug. Both may hold a `/`, so what Pi
/// reported decides before the first `/` does (`resolvePiModelSlug`).
pub fn resolve_slug(slug: &str, reported: &[Value]) -> Option<(String, String)> {
    for model in reported {
        if let (Some(provider), Some(id)) = (text(model, "provider"), text(model, "id"))
            && slug
                .strip_prefix(provider)
                .and_then(|rest| rest.strip_prefix('/'))
                == Some(id)
        {
            return Some((provider.to_owned(), id.to_owned()));
        }
    }
    let at = slug
        .find('/')
        .filter(|at| *at > 0 && *at + 1 < slug.len())?;
    Some((slug[..at].to_owned(), slug[at + 1..].to_owned()))
}

/// True when Pi reported this very model.
pub fn reported(slug: &str, models: &[Value]) -> bool {
    models.iter().any(|model| {
        text(model, "provider")
            .and_then(|provider| slug.strip_prefix(provider))
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|rest| Some(rest) == text(model, "id"))
    })
}
