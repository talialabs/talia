//! `server.getProviderRuntimeModeLimits`: the permission modes that cannot run
//! in a folder. Only Claude has any: its settings files can turn Auto mode off.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use serde_json::{Value, json};
use talia_claude::settings as claude;
use talia_contracts::ServerSettings;

const DRIVER: &str = "claudeAgent";

/// Where Claude's settings files are looked for.
#[derive(Clone, Debug)]
pub struct ClaudePlaces {
    /// The user's home, where `~` points.
    pub home: PathBuf,
    /// The variables an agent inherits.
    pub env: BTreeMap<OsString, OsString>,
    /// Where an administrator puts settings.
    pub managed: PathBuf,
}

impl ClaudePlaces {
    pub fn current() -> Self {
        Self {
            home: std::env::var_os("HOME").unwrap_or_default().into(),
            env: std::env::vars_os().collect(),
            managed: PathBuf::from("/etc/claude-code"),
        }
    }
}

/// The entry of the instance: as the settings have it, or the built-in one.
fn entry(settings: &ServerSettings, instance: &str) -> Option<Value> {
    let found = settings
        .provider_instances
        .iter()
        .find(|(id, _)| id.as_str() == instance);
    match found {
        Some((_, entry)) if entry.driver.as_str() == DRIVER => serde_json::to_value(entry).ok(),
        Some(_) => None,
        None => (instance == DRIVER).then_some(Value::Null),
    }
}

/// The answer for one instance and folder. Unreadable settings report no limit;
/// the thread's own notice covers a refused mode. Reads files.
pub fn read(places: &ClaudePlaces, settings: &ServerSettings, instance: &str, cwd: &str) -> Value {
    let disabled_by = entry(settings, instance).and_then(|entry| {
        let (mut own, variables) = claude::parse_instance(&entry).ok()?;
        // Only where its settings live is of interest, not its files.
        own.enabled = false;
        let at = claude::Places {
            home: places.home.clone(),
            managed: places.managed.clone(),
        };
        let instance = claude::Instance::new(own, &variables, &places.env, at);
        instance.availability(Some(cwd))?.auto_disabled_by
    });
    let limits: Vec<Value> = disabled_by
        .into_iter()
        .map(|reason| json!({ "mode": "auto", "reason": reason }))
        .collect();
    json!({ "limits": limits })
}
