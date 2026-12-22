//! The models a Claude instance offers: the ones upstream ships that its CLI
//! version can run, the ones the CLI reports besides, and the user's own.
//! Upstream's `ClaudeModelCatalog.ts` and `providerModelsFromSettings`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use talia_claude::catalog::{self, Listed};
use talia_claude_cli::executable::compare_versions;
use talia_contracts::{DateTimeUtc, ModelCapabilities};
use talia_prims::js;

const NEW_FOR_MILLIS: i64 = 7 * 24 * 60 * 60 * 1000;
const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const FAMILY_ALIASES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
const EFFORT_LABELS: [(&str, &str); 5] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
];

fn is_new(model: &Listed, now: i64) -> bool {
    !model.is_legacy
        && model
            .released_at
            .as_deref()
            .and_then(|released| DateTimeUtc::parse(released).ok())
            .is_some_and(|released| (0..NEW_FOR_MILLIS).contains(&(now - released.epoch_millis())))
}

fn listing(model: &Listed, now: i64) -> Value {
    let mut out = json!({"slug": model.slug, "name": model.name});
    if let Some(short) = &model.short_name {
        out["shortName"] = short.as_str().into();
    }
    if let Some(provider) = &model.sub_provider {
        out["subProvider"] = provider.as_str().into();
    }
    if !model.aliases.is_empty() {
        out["aliases"] = json!(model.aliases);
    }
    if is_new(model, now) {
        out["badge"] = "new".into();
    }
    out["isCustom"] = false.into();
    if model.is_default {
        out["isDefault"] = true.into();
    }
    if model.is_legacy {
        out["isLegacy"] = true.into();
    }
    out["capabilities"] = json!({"optionDescriptors": model.option_descriptors});
    out
}

fn runs_on(model: &Listed, version: Option<&str>) -> bool {
    let (min, max) = (&model.min_version, &model.max_version_exclusive);
    if min.is_none() && max.is_none() {
        return true;
    }
    let Some(version) = version else { return false };
    let before = |bound: &str| compare_versions(version, bound) == Ordering::Less;
    !min.as_deref().is_some_and(before) && max.as_deref().is_none_or(before)
}

/// Every model upstream ships, whatever the CLI can run.
pub fn all(now: i64) -> Vec<Value> {
    catalog::listed()
        .iter()
        .map(|model| listing(model, now))
        .collect()
}

/// Those this version of Claude Code can run.
pub fn for_version(version: Option<&str>, now: i64) -> Vec<Value> {
    catalog::listed()
        .iter()
        .filter(|model| runs_on(model, version))
        .map(|model| listing(model, now))
        .collect()
}

/// The models an update of the CLI would add.
pub fn update_required(version: Option<&str>, now: i64) -> Vec<Value> {
    let Some(version) = version else {
        return Vec::new();
    };
    catalog::listed()
        .iter()
        .filter_map(|model| {
            let min = model.min_version.as_deref()?;
            if model.is_legacy || compare_versions(version, min) != Ordering::Less {
                return None;
            }
            let mut out = json!({"slug": model.slug, "name": model.name});
            if is_new(model, now) {
                out["badge"] = "new".into();
            }
            out["minVersion"] = min.into();
            Some(out)
        })
        .collect()
}

/// Names the oldest release that would bring a model the CLI lacks now.
pub fn upgrade_message(version: Option<&str>) -> Option<String> {
    let (min, model) = catalog::listed()
        .iter()
        .filter_map(|model| Some((model.min_version.as_deref()?, model)))
        .filter(|(min, _)| {
            version.is_none_or(|version| compare_versions(version, min) == Ordering::Less)
        })
        .min_by(|(a, _), (b, _)| compare_versions(a, b))?;
    let label = version.map_or_else(|| "the installed version".to_owned(), |v| format!("v{v}"));
    Some(format!(
        "Claude Code {label} is too old for {}. Upgrade to v{min} or newer to access it.",
        model.name
    ))
}

struct Custom {
    slug: String,
    name: String,
    /// The user's option descriptors, if they gave any that read.
    descriptors: Option<Vec<Value>>,
}

/// `readCustomModelEntries`.
fn custom_entries(custom: &[Value]) -> Vec<Custom> {
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .map(js::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let mut entries: Vec<Custom> = Vec::new();
    for raw in custom {
        let Some(slug) = text(Some(raw)).or_else(|| text(raw.get("slug"))) else {
            continue;
        };
        if entries.iter().any(|entry| entry.slug == slug) {
            continue;
        }
        let descriptors = raw
            .get("capabilities")
            .filter(|capabilities| !capabilities.is_null())
            .and_then(|capabilities| {
                serde_json::from_value::<ModelCapabilities>(capabilities.clone()).ok()
            })
            .and_then(|capabilities| {
                serde_json::to_value(
                    capabilities
                        .option_descriptors
                        .flatten()
                        .unwrap_or_default(),
                )
                .ok()
            })
            .and_then(|descriptors| descriptors.as_array().cloned());
        entries.push(Custom {
            name: text(raw.get("name")).unwrap_or_else(|| slug.clone()),
            slug,
            descriptors,
        });
    }
    entries
}

/// `withUltracodeToggle`: ultracode was an effort before it became a switch of
/// its own.
fn with_ultracode_toggle(mut descriptors: Vec<Value>) -> Vec<Value> {
    let found = descriptors.iter().position(|descriptor| {
        descriptor["id"] == "effort"
            && descriptor["type"] == "select"
            && descriptor["options"]
                .as_array()
                .is_some_and(|options| options.iter().any(|option| option["id"] == "ultracode"))
    });
    let Some(at) = found else { return descriptors };
    let effort = &mut descriptors[at];
    let options = effort["options"].as_array().cloned().unwrap_or_default();
    let default = effort["currentValue"].as_str().or_else(|| {
        options
            .iter()
            .find(|option| option["isDefault"] == true)
            .and_then(|option| option["id"].as_str())
    });
    let by_default = default == Some("ultracode");
    let has_xhigh = options.iter().any(|option| option["id"] == "xhigh");
    let options: Vec<Value> = options
        .into_iter()
        .filter_map(|mut option| {
            let is_default = option["isDefault"] == true;
            if option["id"] == "ultracode" {
                if has_xhigh {
                    return None;
                }
                let mut replaced = json!({"id": "xhigh", "label": "Extra High"});
                if is_default {
                    replaced["isDefault"] = true.into();
                }
                return Some(replaced);
            }
            if by_default {
                if let Some(option) = option.as_object_mut() {
                    option.shift_remove("isDefault");
                }
                if option["id"] == "xhigh" {
                    option["isDefault"] = true.into();
                }
            }
            Some(option)
        })
        .collect();
    effort["options"] = options.into();
    if effort["currentValue"] == "ultracode" {
        effort["currentValue"] = "xhigh".into();
    }
    let mut toggle = json!({"id": "ultracode", "label": "Ultracode", "type": "boolean"});
    if by_default {
        toggle["currentValue"] = true.into();
    }
    descriptors.insert(at + 1, toggle);
    descriptors
}

/// The user's custom models after the others: a name of their own replaces a
/// built-in one's, and new slugs are added.
pub fn with_custom(mut models: Vec<Value>, custom: &[Value]) -> Vec<Value> {
    let entries = custom_entries(custom);
    for model in &mut models {
        let renamed = entries
            .iter()
            .find(|entry| entry.name != entry.slug && model["slug"] == entry.slug.as_str());
        if let (Some(entry), Some(model)) = (renamed, model.as_object_mut()) {
            model.shift_remove("shortName");
            model.insert("name".into(), entry.name.as_str().into());
        }
    }
    let mut seen: HashSet<String> = models
        .iter()
        .filter_map(|model| model["slug"].as_str().map(str::to_owned))
        .collect();
    for entry in entries {
        if !seen.insert(entry.slug.clone()) {
            continue;
        }
        let descriptors = with_ultracode_toggle(entry.descriptors.unwrap_or_default());
        models.push(json!({
            "slug": entry.slug,
            "name": entry.name,
            "isCustom": true,
            "capabilities": {"optionDescriptors": descriptors},
        }));
    }
    models
}

/// Drops a `[1m]`-like suffix.
fn without_window(id: &str) -> &str {
    let id = match id.strip_suffix(']').and_then(|rest| rest.rfind('[')) {
        // The suffix holds no `]` of its own.
        Some(open) if !id[open..id.len() - 1].contains(']') => &id[..open],
        _ => id,
    };
    js::trim(id)
}

fn id_of(value: &str) -> String {
    js::to_lower_case(without_window(value))
}

/// Takes off what Bedrock and Vertex add to a model id.
fn undecorated(id: &str) -> &str {
    let mut id = match id.find("anthropic.") {
        Some(0) => &id["anthropic.".len()..],
        Some(at)
            if id[..at].ends_with('.')
                && id[..at - 1]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-')
                && at > 1 =>
        {
            &id[at + "anthropic.".len()..]
        }
        _ => id,
    };
    // `-v<n>` or `-v<n>:<n>` at the end.
    if let Some(at) = id.rfind("-v") {
        let version = &id[at + 2..];
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let matches = match version.split_once(':') {
            Some((major, minor)) => digits(major) && digits(minor),
            None => digits(version),
        };
        if matches {
            id = &id[..at];
        }
    }
    id.rfind('@').map_or(id, |at| &id[..at])
}

fn without_date(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((rest, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => id,
    }
}

/// The models the CLI lists that upstream does not ship (`claudeReportedModels`),
/// and whether any of them is one a gateway serves.
pub fn reported(custom: &[Value], reported: &[Value]) -> (Vec<Value>, bool) {
    let catalog_ids: HashSet<String> = catalog::listed()
        .iter()
        .flat_map(|model| std::iter::once(&model.slug).chain(&model.aliases))
        .map(|id| id_of(id))
        .collect();
    let custom_ids: HashSet<String> = custom_entries(custom)
        .iter()
        .map(|entry| id_of(&entry.slug))
        .collect();
    let mut known: HashSet<String> = catalog_ids.union(&custom_ids).cloned().collect();
    let text = |info: &Value, key: &str| js::trim(info[key].as_str().unwrap_or("")).to_owned();

    // A family row's target can also be listed on its own with a label.
    let mut labels: HashMap<String, String> = HashMap::new();
    for info in reported {
        let value = text(info, "value");
        let id = id_of(&value);
        let label = text(info, "displayName");
        if !FAMILY_ALIASES.contains(&id.as_str()) && !label.is_empty() && label != value {
            labels.entry(id).or_insert(label);
        }
    }

    let mut has_other = false;
    let mut models = Vec::new();
    for info in reported {
        let slug = text(info, "value");
        // `default` points at the CLI's own default model.
        if slug.is_empty() || slug == "default" {
            continue;
        }
        let value_id = id_of(&slug);
        let resolved = info["resolvedModel"].as_str().unwrap_or("");
        let resolved_id = id_of(resolved);
        let family = FAMILY_ALIASES.contains(&value_id.as_str());
        let resolved_known = catalog_ids.contains(&resolved_id);
        let resolved_known_undecorated = catalog_ids.contains(undecorated(&resolved_id));
        let gateway = if catalog_ids.contains(&value_id) {
            !resolved_id.is_empty()
                && (custom_ids.contains(&value_id) || custom_ids.contains(&resolved_id))
                && !resolved_known
                && !resolved_known_undecorated
        } else {
            custom_ids.contains(&value_id) || !resolved_known
        };
        has_other |= gateway && !family;
        // A model that only an environment variable names shows as a family row.
        let routed = (family
            && !resolved_id.is_empty()
            && !resolved_known
            && !resolved_known_undecorated
            && !catalog_ids.contains(without_date(&resolved_id)))
        .then(|| without_window(resolved).to_owned());
        let row: Vec<&String> = if routed.is_some() {
            vec![&resolved_id]
        } else {
            [&value_id, &resolved_id]
                .into_iter()
                .filter(|id| !id.is_empty())
                .collect()
        };
        if row.iter().any(|id| known.contains(*id)) {
            continue;
        }
        known.extend(row.into_iter().cloned());

        let name = match &routed {
            Some(routed) => labels.get(&resolved_id).unwrap_or(routed).clone(),
            None => Some(text(info, "displayName"))
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| slug.clone()),
        };
        let efforts: Vec<&str> = if info["supportsEffort"] == true {
            info["supportedEffortLevels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect()
        } else {
            Vec::new()
        };
        let descriptors = if efforts.is_empty() {
            json!([])
        } else {
            // `default` sends no effort, so the CLI picks one.
            let mut options = vec![json!({"id": "default", "label": "Default", "isDefault": true})];
            options.extend(efforts.into_iter().map(|id| {
                let label = EFFORT_LABELS
                    .iter()
                    .find(|(effort, _)| *effort == id)
                    .map_or(id, |(_, label)| label);
                json!({"id": id, "label": label})
            }));
            json!([{"id": "effort", "label": "Reasoning", "type": "select", "options": options}])
        };
        models.push(json!({
            "slug": routed.unwrap_or(slug),
            "name": name,
            "isCustom": false,
            "capabilities": {"optionDescriptors": descriptors},
        }));
    }
    (models, has_other)
}

fn rank(level: &str) -> Option<usize> {
    EFFORT_LEVELS.iter().position(|known| *known == level)
}

/// One settings file's effort caps.
struct Cap {
    all: Option<usize>,
    by_model: HashMap<&'static str, usize>,
}

/// The model a `modelSettings` key names, as Claude Code reads it: a family
/// alias, or the longest slug the key contains.
fn settings_key(key: &str) -> Option<&'static str> {
    let lowered = js::to_lower_case(js::trim(key));
    let unsuffixed = lowered.strip_suffix("[1m]").unwrap_or(&lowered);
    let models = catalog::listed();
    if FAMILY_ALIASES.contains(&unsuffixed) {
        return models
            .iter()
            .find(|model| model.aliases.iter().any(|alias| alias == unsuffixed))
            .map(|model| model.slug.as_str());
    }
    let mut found: Option<&'static str> = None;
    for model in models {
        if lowered.contains(&model.slug) && model.slug.len() > found.map_or(0, str::len) {
            found = Some(&model.slug);
        }
    }
    found
}

fn cap_of(settings: &Value) -> Option<Cap> {
    let level = |value: &Value| value.as_str().and_then(rank);
    let all = level(&settings["maxEffortLevel"]);
    let mut by_model: HashMap<&'static str, usize> = HashMap::new();
    for (key, model) in settings["modelSettings"].as_object().into_iter().flatten() {
        let (Some(level), Some(slug)) = (level(&model["maxEffortLevel"]), settings_key(key)) else {
            continue;
        };
        let kept = by_model.entry(slug).or_insert(level);
        *kept = (*kept).min(level);
    }
    (all.is_some() || !by_model.is_empty()).then_some(Cap { all, by_model })
}

/// Relabels the efforts a `maxEffortLevel` setting stops the CLI from running.
/// `settings` is the answer to `get_settings`.
pub fn cap_efforts(mut models: Vec<Value>, settings: &Value) -> Vec<Value> {
    let caps: Vec<Cap> = match settings["sources"].as_array() {
        Some(sources) => sources
            .iter()
            .filter_map(|source| cap_of(&source["settings"]))
            .collect(),
        None => cap_of(&settings["effective"]).into_iter().collect(),
    };
    if caps.is_empty() {
        return models;
    }
    let max = EFFORT_LEVELS.len() - 1;
    for model in &mut models {
        if model["isCustom"] == true {
            continue;
        }
        let slug = model["slug"].as_str().unwrap_or("").to_owned();
        let lowest = caps
            .iter()
            .filter_map(|cap| cap.by_model.get(slug.as_str()).copied().or(cap.all))
            .filter(|&level| level != max)
            .min();
        let Some(lowest) = lowest else { continue };
        let listed = catalog::listed().iter().find(|listed| listed.slug == slug);
        let descriptors = model
            .pointer_mut("/capabilities/optionDescriptors")
            .and_then(Value::as_array_mut);
        for descriptor in descriptors.into_iter().flatten() {
            if descriptor["id"] != "effort" || descriptor["type"] != "select" {
                continue;
            }
            let Some(options) = descriptor["options"].as_array_mut() else {
                continue;
            };
            let cap = options
                .iter()
                .filter_map(|option| {
                    let rank = option["id"].as_str().and_then(rank)?;
                    (rank <= lowest).then_some((rank, option["label"].as_str()?.to_owned()))
                })
                .max_by_key(|(rank, _)| *rank);
            let Some((cap, cap_label)) = cap else {
                continue;
            };
            for option in options {
                let id = option["id"].as_str().unwrap_or("");
                let own = rank(id);
                let sent = listed
                    .map_or(Some(id), |listed| listed.run_effort(id))
                    .and_then(rank);
                let shown = own.or(sent);
                let runs = sent.or(own);
                if shown.is_some_and(|r| r > cap) && runs.is_some_and(|r| r > cap) {
                    let label = option["label"].as_str().unwrap_or("");
                    option["label"] = format!("{label} (capped to {cap_label})").into();
                }
            }
        }
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_new_for_a_week() {
        let model: Listed = serde_json::from_value(
            json!({"slug": "s", "name": "S", "releasedAt": "2026-01-10T00:00:00Z"}),
        )
        .unwrap();
        let released = DateTimeUtc::parse("2026-01-10T00:00:00Z")
            .unwrap()
            .epoch_millis();
        assert_eq!(listing(&model, released - 1)["badge"], Value::Null);
        assert_eq!(listing(&model, released)["badge"], "new");
        assert_eq!(
            listing(&model, released + NEW_FOR_MILLIS)["badge"],
            Value::Null
        );
    }

    #[test]
    fn cloud_ids_lose_their_decoration() {
        assert_eq!(
            undecorated("us.anthropic.claude-opus-4-6-v1:0"),
            "claude-opus-4-6"
        );
        assert_eq!(undecorated("anthropic.claude-x-v2"), "claude-x");
        assert_eq!(undecorated("claude-opus-4-6@20251101"), "claude-opus-4-6");
        assert_eq!(undecorated("my.anthropic.thing"), "thing");
        assert_eq!(without_window("opus[1m]"), "opus");
    }
}
