//! What the rows of the list are drawn with that the list itself does not say, of the server's
//! configuration (upstream web keeps the whole of it, `connection/storage.ts`): which program an
//! account runs and what tells it from others, the kind of machine, and whether threads are in
//! groups. Nothing else of the settings is written here.

use serde_json::{Map, Value, json};

use super::disk::{Job, Place, VERSION};

/// What says whose sign an account has.
const PROVIDER: [&str; 7] = [
    "instanceId",
    "driver",
    "displayName",
    "accentColor",
    "enabled",
    "iconUrl",
    "acpRegistryAgentId",
];
const SETTINGS: [&str; 2] = ["environmentIcon", "threadGroupsEnabled"];
/// Of an account that is an agent of the ACP registry, which other accounts have none of.
const AGENT: [&str; 3] = ["source", "agentId", "registryIconUrl"];

fn only(value: &Value, keys: &[&str]) -> Map<String, Value> {
    let said = keys.iter().filter_map(|key| {
        let value = value.get(key).filter(|value| !value.is_null())?;
        Some(((*key).to_owned(), value.clone()))
    });
    said.collect()
}

fn providers(all: &Value) -> Value {
    let all = all.as_array().into_iter().flatten();
    all.map(|one| only(one, &PROVIDER)).collect()
}

fn settings(all: &Value) -> Value {
    let mut kept = only(all, &SETTINGS);
    let instances = all["providerInstances"].as_object().into_iter().flatten();
    let instances: Map<String, Value> = instances
        .filter(|(_, one)| one["driver"] == "acpRegistry")
        .map(|(id, one)| {
            let agent = json!({"config": only(&one["config"], &AGENT)});
            (id.clone(), agent)
        })
        .collect();
    if !instances.is_empty() {
        kept.insert("providerInstances".to_owned(), instances.into());
    }
    kept.into()
}

#[derive(Default)]
pub(super) struct ConfigCopy {
    /// None until a whole configuration arrived.
    kept: Option<Value>,
}

impl ConfigCopy {
    /// Takes one item of the configuration's stream. What is to be written, if that is different
    /// now: most of what the server says there is of limits and load.
    pub(super) fn hear(&mut self, event: &Value) -> Option<Job> {
        let mut now = self.kept.clone();
        match (event["type"].as_str()?, &mut now) {
            ("snapshot", now) => {
                let config = &event["config"];
                *now = Some(json!({
                    "providers": providers(&config["providers"]),
                    "settings": settings(&config["settings"]),
                    "environment": {"platform": only(&config["environment"]["platform"], &["machine"])},
                }));
            }
            ("providerStatuses", Some(now)) => {
                now["providers"] = providers(&event["payload"]["providers"]);
            }
            ("settingsUpdated", Some(now)) => {
                now["settings"] = settings(&event["payload"]["settings"]);
            }
            _ => return None,
        }
        if now == self.kept {
            return None;
        }
        self.kept.clone_from(&now);
        now.map(Job::Config)
    }
}

/// The configuration as it was kept, in the shape the server sends it.
pub(super) fn read(place: &Place) -> Option<Value> {
    let text = std::fs::read(place.config()).ok()?;
    let mut file: Value = serde_json::from_slice(&text).ok()?;
    let config = file["config"].take();
    (file["version"] == VERSION && config.is_object()).then_some(config)
}
