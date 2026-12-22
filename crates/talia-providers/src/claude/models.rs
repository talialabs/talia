//! The models a Claude instance offers: the ones of the manifest that its CLI
//! version can run, the ones the CLI reports besides, and the user's own.
//! Upstream's `ClaudeModelCatalog.ts` and `providerModelsFromSettings`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use talia_claude::catalog::{Listed, undecorated, without_window};
use talia_claude::manifest::with_ultracode_toggle;
use talia_claude_cli::executable::compare_versions;
use talia_contracts::ModelCapabilities;
use talia_prims::js;

const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const FAMILY_ALIASES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
const EFFORT_LABELS: [(&str, &str); 5] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
];

fn runs_on(model: &Listed, version: Option<&str>) -> bool {
    let (min, max) = (&model.min_version, &model.max_version_exclusive);
    if min.is_none() && max.is_none() {
        return true;
    }
    let Some(version) = version else { return false };
    let before = |bound: &str| compare_versions(version, bound) == Ordering::Less;
    !min.as_deref().is_some_and(before) && max.as_deref().is_none_or(before)
}

/// Every model of the manifest, whatever the CLI can run.
pub fn all(listed: &[Listed], now: i64) -> Vec<Value> {
    listed.iter().map(|model| model.server_model(now)).collect()
}

/// Those this version of Claude Code can run.
pub fn for_version(listed: &[Listed], version: Option<&str>, now: i64) -> Vec<Value> {
    listed
        .iter()
        .filter(|model| runs_on(model, version))
        .map(|model| model.server_model(now))
        .collect()
}

/// The models an update of the CLI would add.
pub fn update_required(listed: &[Listed], version: Option<&str>, now: i64) -> Vec<Value> {
    let Some(version) = version else {
        return Vec::new();
    };
    listed
        .iter()
        .filter_map(|model| {
            let min = model.min_version.as_deref()?;
            if model.is_legacy || compare_versions(version, min) != Ordering::Less {
                return None;
            }
            let mut out = json!({"slug": model.slug, "name": model.name});
            if model.is_new(now) {
                out["badge"] = "new".into();
            }
            out["minVersion"] = min.into();
            Some(out)
        })
        .collect()
}

/// Names the oldest release that would bring a model the CLI lacks now.
pub fn upgrade_message(listed: &[Listed], version: Option<&str>) -> Option<String> {
    let (min, model) = listed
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

fn id_of(value: &str) -> String {
    js::to_lower_case(without_window(value))
}

fn without_date(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((rest, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => id,
    }
}

/// The models the CLI lists that upstream does not ship (`claudeReportedModels`),
/// and whether any of them is one a gateway serves.
pub fn reported(listed: &[Listed], custom: &[Value], reported: &[Value]) -> (Vec<Value>, bool) {
    let catalog_ids: HashSet<String> = listed
        .iter()
        .flat_map(|model| std::iter::once(&model.slug).chain(model.aliases()))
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
        let resolved_known_undecorated = catalog_ids.contains(&undecorated(&resolved_id));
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
struct Cap<'a> {
    all: Option<usize>,
    by_model: HashMap<&'a str, usize>,
}

/// The model a `modelSettings` key names, as Claude Code reads it: a family
/// alias, or the longest slug the key contains.
fn settings_key<'a>(listed: &'a [Listed], key: &str) -> Option<&'a str> {
    let lowered = js::to_lower_case(js::trim(key));
    let unsuffixed = lowered.strip_suffix("[1m]").unwrap_or(&lowered);
    if FAMILY_ALIASES.contains(&unsuffixed) {
        return listed
            .iter()
            .find(|model| model.aliases().iter().any(|alias| alias == unsuffixed))
            .map(|model| model.slug.as_str());
    }
    let mut found: Option<&'a str> = None;
    for model in listed {
        if lowered.contains(&model.slug) && model.slug.len() > found.map_or(0, str::len) {
            found = Some(&model.slug);
        }
    }
    found
}

fn cap_of<'a>(listed: &'a [Listed], settings: &Value) -> Option<Cap<'a>> {
    let level = |value: &Value| value.as_str().and_then(rank);
    let all = level(&settings["maxEffortLevel"]);
    let mut by_model: HashMap<&'a str, usize> = HashMap::new();
    for (key, model) in settings["modelSettings"].as_object().into_iter().flatten() {
        let slug = settings_key(listed, key);
        let (Some(level), Some(slug)) = (level(&model["maxEffortLevel"]), slug) else {
            continue;
        };
        let kept = by_model.entry(slug).or_insert(level);
        *kept = (*kept).min(level);
    }
    (all.is_some() || !by_model.is_empty()).then_some(Cap { all, by_model })
}

/// Relabels the efforts a `maxEffortLevel` setting stops the CLI from running.
/// `settings` is the answer to `get_settings`.
pub fn cap_efforts(listed: &[Listed], mut models: Vec<Value>, settings: &Value) -> Vec<Value> {
    let caps: Vec<Cap> = match settings["sources"].as_array() {
        Some(sources) => sources
            .iter()
            .filter_map(|source| cap_of(listed, &source["settings"]))
            .collect(),
        None => cap_of(listed, &settings["effective"]).into_iter().collect(),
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
        let entry = listed.iter().find(|entry| entry.slug == slug);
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
                let sent = entry
                    .map_or(Some(id), |entry| entry.run_effort(id))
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
