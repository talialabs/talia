//! New threads spread by load: which of the machines that have a project a new thread starts on
//! (`packages/client-runtime/src/load-balancing.ts`, `useDraftEnvironmentRouting.ts`), what each
//! server says of its load (`server.getHostResources`), and what this device chose about it.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Store;
use crate::time::Millis;

/// Asks a server what its machine has to spare.
pub const RESOURCES: &str = "server.getHostResources";
/// An answer older than this chooses nothing (`HOST_RESOURCES_FRESH_MS`).
pub const FRESH: Millis = 15_000;
/// A question not answered by then has failed.
pub const PATIENCE: Millis = 5_000;
/// The preferences of the settings: what each is called and weighs.
pub const PREFERENCES: [(&str, u8); 4] = [
    ("Prefer", 100),
    ("Normal", 50),
    ("Less often", 25),
    ("Manual only", 0),
];
/// How many new threads chosen by hand are remembered.
const HELD: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resources {
    pub sampled_at: i64,
    pub cpu_utilization: Option<f64>,
    pub cpu_count: u64,
    pub available_memory: u64,
    pub total_memory: u64,
}

impl Resources {
    /// None for an answer that cannot be read.
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        Some(Self {
            sampled_at: answer["sampledAt"].as_i64()?,
            cpu_utilization: match &answer["cpuUtilization"] {
                Value::Null => None,
                number => Some(number.as_f64()?),
            },
            cpu_count: answer["cpuCount"].as_u64()?,
            available_memory: answer["availableMemoryBytes"].as_u64()?,
            total_memory: answer["totalMemoryBytes"].as_u64()?,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub environment: &'a str,
    pub resources: Option<Resources>,
    /// When this app got the answer: the clocks of two machines are not compared.
    pub received_at: Option<Millis>,
    pub weight: f64,
    /// False for a machine that says it is often off (`alwaysOn`).
    pub always_on: bool,
}

/// `chooseLoadBalancedEnvironment`: the most free CPU and memory by weight; a machine that stays
/// on goes before any that does not.
#[must_use]
#[allow(clippy::cast_precision_loss, reason = "as the web app's doubles do it")]
pub fn choose<'a>(candidates: &[Candidate<'a>], now: Millis) -> Option<&'a str> {
    let mut selected = None;
    let mut best = 0.0;
    let mut selected_stays = false;
    for one in candidates {
        let Some(resources) = one.resources else {
            continue;
        };
        let sampled = one.received_at.unwrap_or(resources.sampled_at);
        let Some(used) = resources.cpu_utilization else {
            continue;
        };
        if !one.weight.is_finite()
            || one.weight <= 0.0
            || now - sampled > FRESH
            || sampled > now + 5_000
            || used >= 0.95
            || resources.total_memory == 0
            || resources.cpu_count == 0
        {
            continue;
        }
        let free = resources.available_memory as f64 / resources.total_memory as f64;
        if free <= 0.05 {
            continue;
        }
        let score = one.weight * resources.cpu_count as f64 * (1.0 - used) * free;
        let stays = one.always_on;
        let better = if stays == selected_stays {
            score > best
        } else {
            stays
        };
        if better {
            selected = Some(one.environment);
            best = score;
            selected_stays = stays;
        }
    }
    selected
}

/// Drivers that are off unless the settings turn them on (`DEFAULT_DISABLED_PROVIDER_DRIVERS`).
const OFF_BY_DEFAULT: [&str; 7] = [
    "cursor",
    "fx",
    "kiro",
    "muse",
    "pi",
    "opencode",
    "antigravity",
];

fn config_flag(instance: &Value) -> Option<bool> {
    instance["config"].as_object()?.get("enabled")?.as_bool()
}

/// `resolveReportedProviderEnabled`: whether the settings let this project use a provider that
/// the server reports.
#[must_use]
pub fn enabled(settings: &Value, project: &str, provider: &Value) -> bool {
    let id = provider["instanceId"].as_str().unwrap_or_default();
    let instance = settings["providerInstances"].get(id);
    let configured =
        settings["projectSettingsOverrides"][project]["providerInstances"][id]["enabled"].as_bool();
    // A signed-in Grok of an older server is still taken.
    let grok = provider["driver"] == "grok"
        && provider["enabled"] == true
        && provider["installed"] == true
        && provider["availability"] != "unavailable"
        && provider["auth"]["status"] != "unauthenticated";
    if grok {
        return configured.unwrap_or_else(|| {
            instance.is_none_or(|instance| {
                instance["enabled"] != false && config_flag(instance) != Some(false)
            })
        });
    }
    if instance.is_some_and(|instance| instance["driver"] == "grok") {
        return false;
    }
    if let Some(chosen) = configured {
        return chosen;
    }
    match instance {
        Some(instance) => {
            if instance["enabled"] == false || config_flag(instance) == Some(false) {
                return false;
            }
            (instance["enabled"].as_bool())
                .or_else(|| config_flag(instance))
                .unwrap_or_else(|| {
                    let driver = instance["driver"].as_str().unwrap_or_default();
                    !OFF_BY_DEFAULT.contains(&driver)
                })
        }
        None => matches!(id, "codex" | "claudeAgent"),
    }
}

/// Whether a server's configuration has a provider that a new thread of this project could run on:
/// of this driver, and this instance where one was chosen.
#[must_use]
pub fn usable(config: &Value, project: &str, instance: Option<&str>, driver: &str) -> bool {
    let providers = config["providers"].as_array();
    let mut providers = providers.into_iter().flatten();
    providers.any(|one| {
        instance.is_none_or(|id| one["instanceId"] == id)
            && one["driver"] == driver
            && if config["settings"].is_object() {
                enabled(&config["settings"], project, one)
            } else {
                one["enabled"] == true
            }
            && one["installed"] == true
            && one["status"] != "error"
            && one["auth"]["status"] != "unauthenticated"
            && one["availability"] != "unavailable"
    })
}

/// Whether this project can be worked in with an account (`resolveComposerProviderSelection`);
/// true as long as the server has not told its accounts.
#[must_use]
pub fn offers(config: &Value, project: &str, instance: &str) -> bool {
    let providers = config["providers"].as_array();
    let Some(providers) = providers.filter(|all| !all.is_empty()) else {
        return true;
    };
    let one = providers.iter().find(|one| one["instanceId"] == instance);
    one.is_some_and(|one| on(config, project, one))
}

/// Whether this project may use an account of the server's list, as far as the settings go.
pub(crate) fn on(config: &Value, project: &str, one: &Value) -> bool {
    one["availability"] != "unavailable"
        && if config["settings"].is_object() {
            enabled(&config["settings"], project, one)
        } else {
            one["enabled"] == true
        }
}

/// The web app's words where a send waits and no machine can be chosen
/// (`loadBalancingSendWarning`): the title and what it says under it.
#[must_use]
pub fn warning(pending: bool) -> (&'static str, &'static str) {
    if pending {
        (
            "Checking machine resources",
            "Resource checks are still running. You can choose a machine in the composer.",
        )
    } else {
        (
            "Choose a machine to continue",
            "No eligible machine has available resources. Choose a machine in the composer to \
             override.",
        )
    }
}

/// What this device chose about spreading new threads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Balancing {
    pub enabled: bool,
    /// By environment, 0 to 100; 50 where none is kept.
    pub weights: BTreeMap<String, u8>,
    /// New threads whose machine was chosen by hand: they are not moved.
    pub manual: BTreeSet<String>,
}

impl Balancing {
    #[must_use]
    pub fn weight(&self, environment: &str) -> u8 {
        self.weights.get(environment).copied().unwrap_or(50)
    }

    /// The preference that a weight shows as (`loadPreferenceForWeight`).
    #[must_use]
    pub fn preference(&self, environment: &str) -> u8 {
        match self.weight(environment) {
            50 => 50,
            0 => 0,
            less if less < 50 => 25,
            _ => 100,
        }
    }

    pub fn hold(&mut self, draft: &str) {
        self.manual.insert(draft.to_owned());
        while self.manual.len() > HELD {
            self.manual.pop_first();
        }
    }
}

const FILE: &str = "balancing.json";

impl Store {
    /// Nothing is chosen when the file cannot be read.
    #[must_use]
    pub fn balancing(&self) -> Balancing {
        let kept = std::fs::read(self.folder().join(FILE));
        let kept = kept
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        kept.unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_balancing(&self, chosen: &Balancing) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let bytes = serde_json::to_vec(chosen).map_err(io::Error::other)?;
        self.put_file(FILE, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weight_shows_as_the_nearest_preference() {
        let mut chosen = Balancing::default();
        assert_eq!(chosen.preference("a"), 50);
        for (weight, shown) in [(1, 25), (49, 25), (50, 50), (51, 100), (0, 0)] {
            chosen.weights.insert("a".into(), weight);
            assert_eq!(chosen.preference("a"), shown, "{weight}");
        }
    }
}
