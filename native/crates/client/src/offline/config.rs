//! What the first page is drawn with that the list and the thread do not say, of the server's
//! configuration (upstream web keeps the whole of it, `connection/storage.ts`): which program an
//! account runs and what tells it from others, its models with their options, what was last read of
//! its limits, the kind of machine, and whether threads are in groups. Nothing else of the settings
//! is written here, and nothing of who is signed in.

use serde_json::{Map, Value, json};

use super::disk::{Job, Place, VERSION};

/// What says whose sign an account has.
const PROVIDER: [&str; 9] = [
    "instanceId",
    "driver",
    "displayName",
    "accentColor",
    "enabled",
    "installed",
    "availability",
    "iconUrl",
    "acpRegistryAgentId",
];
/// What the button of a model says, and by which names a thread may mean it.
const MODEL: [&str; 6] = [
    "slug",
    "name",
    "shortName",
    "subProvider",
    "aliases",
    "isLegacy",
];
/// The same of its effort and the like, whose `options` are [`CHOICE`]s.
const OPTION: [&str; 6] = [
    "id",
    "label",
    "type",
    "role",
    "currentValue",
    "promptInjectedValues",
];
const CHOICE: [&str; 3] = ["id", "label", "isDefault"];
const WINDOW: [&str; 6] = [
    "id",
    "kind",
    "label",
    "usedPercent",
    "resetsAt",
    "windowDurationMins",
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

fn each<T: FromIterator<Value>>(all: &Value, keep: impl Fn(&Value) -> Value) -> T {
    all.as_array().into_iter().flatten().map(keep).collect()
}

fn model(one: &Value) -> Value {
    let mut kept = only(one, &MODEL);
    let options: Vec<Value> = each(&one["capabilities"]["optionDescriptors"], |option| {
        let mut kept = only(option, &OPTION);
        if option["options"].is_array() {
            let choices = each(&option["options"], |one| only(one, &CHOICE).into());
            kept.insert("options".to_owned(), choices);
        }
        kept.into()
    });
    if !options.is_empty() {
        let options = json!({"optionDescriptors": options});
        kept.insert("capabilities".to_owned(), options);
    }
    kept.into()
}

/// Why an account has no limits to show (`ServerProviderUsageLimits`).
const REASONS: [&str; 2] = ["unsupported", "probeFailed"];

/// What was read of an account's limits. None where that is not all that is shown of them: of one
/// whose requests go through a hub, whose numbers are told by the addresses of its accounts, and of
/// one with quotas of another source. Where there are none only the kind of reason is kept, or that
/// access to them has to be granted first, so that their row is there from the start: what the
/// provider says of it may have an address in it.
fn limits(provider: &Value, quoted: &[String]) -> Option<Value> {
    let read = &provider["usageLimits"];
    let asks = read["needsUsageAccess"] == true;
    let none = read["unavailable"].is_object();
    let elsewhere = provider["auth"]["endpoint"].is_string()
        || quoted.iter().any(|one| provider["instanceId"] == **one);
    let windows: Vec<Value> = each(&read["windows"], |one| only(one, &WINDOW).into());
    if elsewhere {
        return None;
    }
    if asks {
        return Some(
            json!({"checkedAt": read["checkedAt"], "windows": [], "needsUsageAccess": true}),
        );
    }
    if none {
        let reason = REASONS
            .into_iter()
            .find(|one| read["unavailable"]["reason"] == *one)?;
        let why = json!({"reason": reason});
        return Some(json!({"checkedAt": read["checkedAt"], "windows": [], "unavailable": why}));
    }
    (!windows.is_empty()).then(|| json!({"checkedAt": read["checkedAt"], "windows": windows}))
}

fn providers(all: &Value, quoted: &[String]) -> Value {
    each(all, |one| {
        let mut kept = only(one, &PROVIDER);
        let models: Vec<Value> = each(&one["models"], model);
        if !models.is_empty() {
            kept.insert("models".to_owned(), models.into());
        }
        if let Some(limits) = limits(one, quoted) {
            kept.insert("usageLimits".to_owned(), limits);
        }
        kept.into()
    })
}

/// The accounts that a source of limits tells quotas of.
fn quoted(sources: &Value) -> Vec<String> {
    let sources = sources.as_array().into_iter().flatten();
    { sources.filter(|source| source["kind"] == "http") }
        .flat_map(|source| source["quotaAccounts"].as_array().into_iter().flatten())
        .filter_map(|one| Some(one["providerInstanceId"].as_str()?.to_owned()))
        .collect()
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
    /// See [`limits`].
    quoted: Vec<String>,
}

impl ConfigCopy {
    /// Takes one item of the configuration's stream. What is to be written, if that is different
    /// now: much of what the server says there is of its load.
    pub(super) fn hear(&mut self, event: &Value) -> Option<Job> {
        let mut now = self.kept.clone();
        match (event["type"].as_str()?, &mut now) {
            ("snapshot", now) => {
                let config = &event["config"];
                self.quoted = quoted(&config["usageLimitSources"]);
                *now = Some(json!({
                    "providers": providers(&config["providers"], &self.quoted),
                    "settings": settings(&config["settings"]),
                    "environment": {"platform": only(&config["environment"]["platform"], &["machine"])},
                }));
            }
            ("providerStatuses", Some(now)) => {
                now["providers"] = providers(&event["payload"]["providers"], &self.quoted);
            }
            ("usageLimitSourcesUpdated", Some(now)) => {
                self.quoted = quoted(&event["payload"]["sources"]);
                for one in now["providers"].as_array_mut().into_iter().flatten() {
                    let is_quoted = self.quoted.iter().any(|id| one["instanceId"] == **id);
                    if is_quoted && let Some(one) = one.as_object_mut() {
                        one.remove("usageLimits");
                    }
                }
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
