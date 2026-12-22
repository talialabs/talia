//! The environment of a terminal opened for a provider instance, as
//! `resolveProviderInstanceTerminalEnvironment` in upstream's `Manager.ts`
//! makes it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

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

/// What the server's own environment has, which the terminal's starts from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Host<'a> {
    pub home: &'a Path,
    pub path: Option<&'a str>,
}

/// Where the vendors' install scripts put a CLI (`withVendorCliInstallPath`),
/// which the server's `PATH` does not have yet: a sign-in terminal must find
/// one that was set up just now.
fn add_install_path(env: &mut BTreeMap<String, String>, unset: &BTreeSet<String>, host: Host<'_>) {
    let path = match env.get("PATH") {
        Some(path) => path.clone(),
        None => match host.path.filter(|_| !unset.contains("PATH")) {
            Some(path) => path.to_owned(),
            None => return,
        },
    };
    let home = env.get("HOME").map(|home| talia_prims::js::trim(home));
    let home = home
        .filter(|home| !home.is_empty())
        .map_or_else(|| host.home.display().to_string(), str::to_owned);
    let install = format!("{home}/.local/bin");
    let same = |entry: &str| entry.trim_end_matches('/') == install.trim_end_matches('/');
    let path = match path.split(':').any(same) {
        true => path,
        false => format!("{path}:{install}"),
    };
    env.insert("PATH".to_owned(), path);
}

/// Adds the instance's variables to what the client asked for.
pub(crate) fn apply(
    settings: &ServerSettings,
    id: &ProviderInstanceId,
    host: Host<'_>,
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
    let home = host.home;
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
    let configured = |key: &str| {
        entry
            .and_then(|entry| entry.config.as_ref()?.get(key)?.as_str())
            .map(talia_prims::js::trim)
            .filter(|path| !path.is_empty())
    };
    // A Codex that the server installs itself has no vendor's script.
    let vendors = match driver {
        "claudeAgent" | "antigravity" => true,
        "codex" => configured("setupMode") != Some("managed"),
        _ => false,
    };
    if vendors {
        add_install_path(env, unset, host);
    }
    let variable = match driver {
        "claudeAgent" => "CLAUDE_CONFIG_DIR",
        "codex" => "CODEX_HOME",
        _ => return Ok(()),
    };
    // A terminal starts in the project, so a relative path would name another
    // folder there than for the server.
    let folder = |path: &str| {
        let path = absolute(Path::new(&expanded(variable, path)));
        path.to_string_lossy().into_owned()
    };
    let shared = configured("homePath").map(folder);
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
        .or_else(|| set(env, variable).map(|path| folder(talia_prims::js::trim(&path))))
        .unwrap_or_else(|| home.join(".codex").to_string_lossy().into_owned());
    if set(env, "CODEX_SQLITE_HOME").is_none() {
        env.insert("CODEX_SQLITE_HOME".to_owned(), shared);
    }
    env.insert(variable.to_owned(), folder(own));
    Ok(())
}

/// Node's `path.resolve`.
fn absolute(path: &Path) -> PathBuf {
    let whole = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut out = PathBuf::new();
    for component in whole.components() {
        if component == Component::ParentDir {
            out.pop();
        } else {
            out.push(component);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(instance: serde_json::Value) -> BTreeMap<String, String> {
        let instances = serde_json::json!({ "providerInstances": { "work": instance } });
        let settings: ServerSettings = serde_json::from_value(instances).unwrap();
        let id = ProviderInstanceId::new("work").unwrap();
        let mut env = BTreeMap::new();
        // Whatever the machine of the test has set.
        let mut unset = BTreeSet::from(["CODEX_SQLITE_HOME".to_owned()]);
        let host = Host {
            home: Path::new("/home/u"),
            path: Some("/usr/bin"),
        };
        apply(&settings, &id, host, &mut env, &mut unset).unwrap();
        env
    }

    #[test]
    fn a_sign_in_terminal_finds_a_cli_that_was_just_set_up() {
        for driver in ["claudeAgent", "codex", "antigravity"] {
            let env = environment(serde_json::json!({ "driver": driver }));
            assert_eq!(env["PATH"], "/usr/bin:/home/u/.local/bin", "{driver}");
        }
        let own = serde_json::json!({
            "driver": "claudeAgent",
            "environment": [
                { "name": "HOME", "value": "/other", "sensitive": false },
                { "name": "PATH", "value": "/opt/bin:/other/.local/bin/", "sensitive": false },
            ],
        });
        assert_eq!(environment(own)["PATH"], "/opt/bin:/other/.local/bin/");
        for none in [
            serde_json::json!({ "driver": "codex", "config": { "setupMode": "managed" } }),
            serde_json::json!({ "driver": "cursor" }),
        ] {
            assert!(!environment(none).contains_key("PATH"));
        }
    }

    #[test]
    fn a_codex_account_gets_its_own_login_and_the_shared_databases() {
        let env = environment(serde_json::json!({
            "driver": "codex",
            "config": { "homePath": "~/main", "shadowHomePath": " ~/work " },
        }));
        assert_eq!(env["CODEX_HOME"], "/home/u/work");
        assert_eq!(env["CODEX_SQLITE_HOME"], "/home/u/main");
    }

    #[test]
    fn a_relative_home_is_the_servers_and_not_the_projects() {
        let here = std::env::current_dir().unwrap();
        let here = |name: &str| here.join(name).display().to_string();
        let env = environment(serde_json::json!({
            "driver": "codex",
            "config": { "homePath": "./main", "shadowHomePath": "x/../work" },
        }));
        assert_eq!(env["CODEX_HOME"], here("work"));
        assert_eq!(env["CODEX_SQLITE_HOME"], here("main"));
        let env = environment(serde_json::json!({
            "driver": "codex",
            "environment": [{ "name": "CODEX_HOME", "value": "main", "sensitive": false }],
            "config": { "shadowHomePath": "/work" },
        }));
        assert_eq!(env["CODEX_SQLITE_HOME"], here("main"));
        for (driver, variable) in [
            ("codex", "CODEX_HOME"),
            ("claudeAgent", "CLAUDE_CONFIG_DIR"),
        ] {
            let config = serde_json::json!({ "homePath": "main" });
            let env = environment(serde_json::json!({ "driver": driver, "config": config }));
            assert_eq!(env[variable], here("main"));
        }
    }
}
