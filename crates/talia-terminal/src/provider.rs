//! The environment of a terminal opened for a provider instance, as
//! `resolveProviderInstanceTerminalEnvironment` in upstream's `Manager.ts`
//! makes it. The folders vendors install their tools into are not added here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use talia_contracts::{ProviderInstanceId, ServerSettings};

use crate::error::TerminalError;
use crate::shell::expand_home;

/// The drivers that have an instance without being set up.
const BUILT_IN: [&str; 9] = [
    "codex",
    "claudeAgent",
    "cursor",
    "fx",
    "opencode",
    "antigravity",
    "kiro",
    "pi",
    "muse",
];

/// Adds the instance's variables to what the client asked for.
pub(crate) fn apply(
    settings: &ServerSettings,
    id: &ProviderInstanceId,
    home: &Path,
    env: &mut BTreeMap<String, String>,
    unset: &mut BTreeSet<String>,
) -> Result<(), TerminalError> {
    let entry = settings.provider_instances.get(id);
    let driver = match entry {
        Some(entry) => entry.driver.as_str(),
        None => BUILT_IN
            .into_iter()
            .find(|driver| *driver == id.as_str())
            .ok_or_else(|| TerminalError::ProviderInstanceNotFound { id: id.clone() })?,
    };
    let expanded = |name: &str, value: &str| {
        let value = expand_home(name, value, home);
        value.to_string_lossy().into_owned()
    };
    let variables = entry.and_then(|entry| entry.environment.as_ref());
    for variable in variables.into_iter().flatten() {
        let name = variable.name.as_str();
        // A secret nobody resolved is taken away rather than set empty.
        if variable.secret.is_some() {
            env.remove(name);
            unset.insert(name.to_owned());
        } else {
            env.insert(name.to_owned(), expanded(name, &variable.value));
        }
    }
    let variable = match driver {
        "claudeAgent" => "CLAUDE_CONFIG_DIR",
        "codex" => "CODEX_HOME",
        _ => return Ok(()),
    };
    let configured = |key: &str| {
        entry
            .and_then(|entry| entry.config.as_ref()?.get(key)?.as_str())
            .map(talia_prims::js::trim)
            .filter(|path| !path.is_empty())
    };
    let shared = configured("homePath").map(|path| expanded(variable, path));
    let Some(own) = configured("shadowHomePath").filter(|_| driver == "codex") else {
        if let Some(path) = shared {
            env.insert(variable.to_owned(), path);
        }
        return Ok(());
    };
    // The login is in the account's own home, the databases in the shared one.
    let set = |env: &BTreeMap<String, String>, name: &str| {
        let value = match env.get(name) {
            Some(value) => Some(value.clone()),
            None if unset.contains(name) => None,
            None => std::env::var(name).ok(),
        };
        value.filter(|value| !talia_prims::js::trim(value).is_empty())
    };
    let shared = shared
        .or_else(|| set(env, variable))
        .unwrap_or_else(|| home.join(".codex").to_string_lossy().into_owned());
    if set(env, "CODEX_SQLITE_HOME").is_none() {
        env.insert("CODEX_SQLITE_HOME".to_owned(), shared);
    }
    env.insert(variable.to_owned(), expanded(variable, own));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_codex_account_gets_its_own_login_and_the_shared_databases() {
        let settings: ServerSettings = serde_json::from_value(serde_json::json!({
            "providerInstances": { "codex_work": {
                "driver": "codex",
                "config": { "homePath": "~/main", "shadowHomePath": " ~/work " },
            } },
        }))
        .unwrap();
        let id = ProviderInstanceId::new("codex_work").unwrap();
        let mut env = BTreeMap::new();
        let mut unset = BTreeSet::from(["CODEX_SQLITE_HOME".to_owned()]);
        apply(&settings, &id, Path::new("/home/u"), &mut env, &mut unset).unwrap();
        assert_eq!(env["CODEX_HOME"], "/home/u/work");
        assert_eq!(env["CODEX_SQLITE_HOME"], "/home/u/main");
    }
}
