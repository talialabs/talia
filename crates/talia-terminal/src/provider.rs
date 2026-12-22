//! The environment of a terminal opened for a provider instance, as
//! `resolveProviderInstanceTerminalEnvironment` in upstream's `Manager.ts`
//! makes it. Shadow homes, Codex's database folder and the folders vendors
//! install their tools into are not added here.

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
    let configured = entry
        .and_then(|entry| entry.config.as_ref()?.get("homePath")?.as_str())
        .map(talia_prims::js::trim)
        .filter(|path| !path.is_empty());
    if let Some(path) = configured {
        env.insert(variable.to_owned(), expanded(variable, path));
    }
    Ok(())
}
