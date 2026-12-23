//! The last daily answers, saved for the start of the next run: a page that
//! asks for something for the moment gets them while the saved scan is still
//! being read (`usage-summary-cache-v1.json`, laid out as upstream's).

use std::collections::HashSet;
use std::path::Path;
use std::time::UNIX_EPOCH;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_contracts::ServerSettings;
use talia_contracts_rpc::UsageSummaryInput;
use talia_prims::collate::locale_compare;

use crate::{VERSION, store};

const FILE: &str = "usage-summary-cache-v1.json";
/// `PERSISTED_SUMMARY_LIMIT`
const LIMIT: usize = 6;

/// The variables that can change where an account's usage is.
const SAFE: [&str; 11] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "HOME",
    "USERPROFILE",
    "PI_CODING_AGENT_DIR",
    "PI_CODING_AGENT_SESSION_DIR",
    "GROK_HOME",
    "OPENCODE_DATA_DIR",
    "XDG_DATA_HOME",
    "ANTIGRAVITY_DATA_DIR",
    "MUSE_HOME",
];

fn hash(value: &str) -> String {
    format!("sha256:{}", crate::hex(&Sha256::digest(value)))
}

/// What of an instance's settings changes an answer, with nothing secret.
fn instance(id: &str, entry: &Value) -> Value {
    let driver = entry["driver"].as_str().unwrap_or_default();
    let config = &entry["config"];
    let flag = config["enabled"].as_bool();
    let given = entry["enabled"].as_bool();
    let enabled = if driver == "grok" {
        given != Some(false) && flag != Some(false) && (given == Some(true) || flag == Some(true))
    } else {
        talia_rules::resolve_provider_instance_enabled(driver, given, entry.get("config"))
    };
    let variables = entry["environment"].as_array().into_iter().flatten();
    let mut safe = IndexMap::new();
    for variable in variables {
        let Some(name) = variable["name"].as_str().filter(|n| SAFE.contains(n)) else {
            continue;
        };
        // A secret that was not found unsets the name.
        let value = variable["value"].as_str().map(|value| {
            let sensitive = variable["sensitive"] == true;
            if sensitive {
                hash(value)
            } else {
                value.to_owned()
            }
        });
        safe.insert(name.to_owned(), value);
    }
    safe.sort_by(|a, _, b, _| locale_compare(a, b));
    let session_dir = (driver == "pi")
        .then(|| config["launchArgs"].as_str())
        .flatten()
        .and_then(crate::pi::launch_session_dir);
    let text = |name: &str| config[name].as_str();
    json!([
        id,
        driver,
        enabled,
        entry["usageAccess"],
        text("setupMode"),
        text("homePath"),
        text("binaryPath"),
        session_dir,
        // Cursor's account is not read here.
        Value::Null,
        safe.into_iter().collect::<Vec<_>>(),
    ])
}

/// `persistedSummaryKey`
pub(crate) fn key(input: &UsageSummaryInput, settings: Option<&ServerSettings>) -> Option<String> {
    let settings = settings?;
    let mut instances: Vec<(&str, Value)> = settings
        .provider_instances
        .iter()
        .map(|(id, instance)| {
            (
                id.as_str(),
                serde_json::to_value(instance).unwrap_or_default(),
            )
        })
        .collect();
    instances.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    let instances: Vec<Value> = instances
        .iter()
        .map(|(id, entry)| instance(id, entry))
        .collect();
    let settings = json!({
        "usageHistoryRetentionDays": settings.usage_history_retention_days,
        "usagePriceOverrides": settings.usage_price_overrides,
        "usageModelAliases": settings.usage_model_aliases,
        "providerInstances": instances,
    });
    let resolution = input.resolution.flatten().map(|r| json!(r));
    talia_json::to_string(&json!([
        input.time_zone,
        input.since_day,
        input.until_day,
        resolution.unwrap_or_else(|| json!("day")),
        input.model_filter.as_ref().and_then(Option::as_ref),
        settings,
    ]))
    .ok()
}

/// The sizes and times of the saved scan and the price list, as they are now:
/// `None` with no saved scan.
pub(crate) fn fingerprint(state_dir: &Path) -> Option<String> {
    let stat = |name: &str| {
        std::fs::metadata(state_dir.join(name)).map_or((0, 0), |file| {
            let modified = file.modified().ok();
            let millis = modified
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |at| at.as_millis());
            (file.len(), millis)
        })
    };
    let scan = stat(store::TRANSCRIPTS);
    let changes = stat(&format!("{}.changes", store::TRANSCRIPTS));
    let rates = stat("usage-model-rates.json");
    let parts = [scan, changes, rates].map(|(size, at)| format!("{size}:{at}"));
    (scan.0 > 0).then(|| parts.join("/"))
}

struct Held {
    answer: Value,
    /// What it was made from: the library's count of changes and the time of
    /// the price list. `None` for one read from the file.
    made_from: Option<(u64, Value)>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    key: String,
    summary: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    version: u64,
    contract_version: u64,
    fingerprint: String,
    entries: Vec<Entry>,
}

#[derive(Default)]
pub(crate) struct Summaries {
    entries: IndexMap<String, Held>,
    loaded: bool,
    /// Of the files the ones read from the file were made from.
    of: Option<String>,
    changed: bool,
}

impl Summaries {
    /// Reads what an earlier run saved, once. Blocks.
    pub(crate) fn load(&mut self, state_dir: &Path) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let saved = std::fs::read(state_dir.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_slice::<Document>(&text).ok())
            .filter(|saved| saved.version == 1 && saved.contract_version == VERSION)
            .filter(|saved| Some(&saved.fingerprint) == fingerprint(state_dir).as_ref());
        let Some(saved) = saved else {
            return;
        };
        self.of = Some(saved.fingerprint);
        for entry in saved.entries {
            self.entries.entry(entry.key).or_insert(Held {
                answer: entry.summary,
                made_from: None,
            });
        }
    }

    /// The answer of an earlier run for `key`, with a mark on every source
    /// that it counted anything of, so that it is asked for again. `None` when
    /// there is none, the saved files changed since, or nothing is marked.
    pub(crate) fn saved(&self, key: &str, state_dir: &Path) -> Option<Value> {
        self.of.as_ref()?;
        if self.of != fingerprint(state_dir) {
            return None;
        }
        let mut answer = self.entries.get(key)?.answer.clone();
        let buckets = answer["buckets"].as_array().into_iter().flatten();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let counted: HashSet<(String, String)> = buckets
            .map(|bucket| (text(&bucket["provider"]), text(&bucket["sourcePath"])))
            .collect();
        let mut marked = false;
        for source in answer["sources"].as_array_mut().into_iter().flatten() {
            let fingerprint = &source["fingerprint"];
            let provider = text(&fingerprint["provider"]);
            let path = text(&fingerprint["resolvedHomePath"]);
            if counted.contains(&(provider.clone(), path))
                || counted.contains(&(provider, String::new()))
            {
                source["refreshing"] = json!(true);
                marked = true;
            }
        }
        marked.then_some(answer)
    }

    /// Keeps the answer to `key`, made when the library had changed
    /// `generation` times.
    pub(crate) fn remember(&mut self, key: String, answer: Value, generation: u64) {
        let priced = answer["pricing"]["fetchedAt"].clone();
        self.entries.shift_remove(&key);
        self.entries.insert(
            key,
            Held {
                answer,
                made_from: Some((generation, priced)),
            },
        );
        if self.entries.len() > LIMIT {
            self.entries.shift_remove_index(0);
        }
        self.changed = true;
    }

    /// Saves them beside the saved scan and price list they were made from,
    /// which have to be on the disk: `generation` and `fetched_at` are what
    /// is there now. One made from anything older is dropped. `old` says
    /// whether what was read from the file still holds. Blocks.
    pub(crate) fn save(
        &mut self,
        state_dir: &Path,
        generation: u64,
        fetched_at: &Value,
        old: bool,
    ) {
        if !self.changed || self.entries.is_empty() {
            return;
        }
        let Some(fingerprint) = fingerprint(state_dir) else {
            return;
        };
        self.entries.retain(|_, held| match &held.made_from {
            None => old,
            Some((made, priced)) => *made == generation && priced == fetched_at,
        });
        if self.entries.is_empty() {
            return;
        }
        let entries = self.entries.iter().map(|(key, held)| Entry {
            key: key.clone(),
            summary: held.answer.clone(),
        });
        let document = Document {
            version: 1,
            contract_version: VERSION,
            fingerprint,
            entries: entries.collect(),
        };
        let written = talia_json::to_string(&document)
            .map_err(std::io::Error::other)
            .and_then(|text| store::replace(&state_dir.join(FILE), &text));
        match written {
            Ok(()) => self.changed = false,
            Err(error) => tracing::warn!(%error, "the usage answers are not saved"),
        }
    }
}
