//! Where each account of an agent keeps its sessions (`resolveHomes`).

use std::collections::HashSet;

use serde_json::Value;
use talia_contracts::{ProviderInstanceConfig, ServerSettingsFullWireProviderInstances};
use talia_contracts_rpc::AgentSessionSource;
use talia_prims::js;
use talia_rules::resolve_provider_instance_enabled;

use super::{Places, folders};
use crate::paths::{expand_home, resolve};

pub(super) struct Home {
    pub instance: String,
    pub path: String,
}

/// One account, as its settings have it.
struct Account<'a> {
    config: Option<&'a ProviderInstanceConfig>,
    places: &'a Places,
}

impl Account<'_> {
    /// A variable the agent would run with.
    fn var(&self, name: &str) -> Option<String> {
        let own = self
            .config
            .and_then(|config| config.environment.as_ref())
            .and_then(|vars| vars.iter().rfind(|var| var.name.as_str() == name));
        match own {
            Some(var) => Some(var.value.clone()),
            None => {
                let value = self.places.env.get(std::ffi::OsStr::new(name))?;
                Some(value.to_string_lossy().into_owned())
            }
        }
    }

    /// A text setting; `Err` when the account's settings are not usable.
    fn setting(&self, name: &str) -> Result<String, ()> {
        let config = self.config.and_then(|config| config.config.as_ref());
        match config.and_then(|config| config.get(name)) {
            None => Ok(String::new()),
            Some(Value::String(text)) => Ok(js::trim(text).to_owned()),
            Some(_) => Err(()),
        }
    }

    fn expanded(&self, path: &str) -> String {
        resolve("/", &expand_home(path, &self.places.home))
    }

    fn below_home(&self, name: &str) -> String {
        format!("{}/{name}", self.places.home)
    }

    /// The first of `candidates` that says something, else a folder of the
    /// user's home.
    fn first(&self, candidates: [Option<String>; 2], default: &str) -> String {
        candidates
            .iter()
            .flatten()
            .map(|path| js::trim(path))
            .find(|path| !path.is_empty())
            .map_or_else(|| self.below_home(default), |path| self.expanded(path))
    }

    /// `resolvePiSessionsDir`.
    fn pi_sessions(&self) -> String {
        let set = |name: &str| self.var(name).filter(|value| !value.is_empty());
        let home = set("HOME").unwrap_or_else(|| self.places.home.clone());
        if let Some(path) = set("PI_CODING_AGENT_SESSION_DIR") {
            return resolve("/", &expand_home(&path, &home));
        }
        let agent = set("PI_CODING_AGENT_DIR").map_or_else(
            || format!("{home}/.pi/agent"),
            |path| resolve("/", &expand_home(&path, &home)),
        );
        let settings = std::fs::read(format!("{agent}/settings.json")).unwrap_or_default();
        let settings: Value = serde_json::from_slice(&settings).unwrap_or_default();
        // A relative folder follows each launch's own, so it names no one place.
        settings["sessionDir"]
            .as_str()
            .filter(|path| !path.is_empty())
            .map(|path| expand_home(path, &home))
            .filter(|path| path.starts_with('/'))
            .map_or_else(|| format!("{agent}/sessions"), |path| resolve("/", &path))
    }

    fn sessions(&self, source: AgentSessionSource) -> Result<String, ()> {
        Ok(match source {
            AgentSessionSource::ClaudeAgent => self.first(
                [
                    Some(self.setting("homePath")?),
                    self.var("CLAUDE_CONFIG_DIR"),
                ],
                ".claude",
            ),
            AgentSessionSource::Codex => {
                let home = self.setting("homePath")?;
                // With a shadow home the variable names the shadow's.
                let inherited = match self.setting("shadowHomePath")?.is_empty() {
                    true => self.var("CODEX_HOME"),
                    false => None,
                };
                self.first([Some(home), inherited], ".codex")
            }
            AgentSessionSource::Pi => self.pi_sessions(),
        })
    }
}

/// The homes of the accounts that are on, the agent's own first, each once.
pub(super) fn of(
    places: &Places,
    instances: &ServerSettingsFullWireProviderInstances,
    source: AgentSessionSource,
) -> Vec<Home> {
    let driver = source.as_str();
    let on = |config: Option<&ProviderInstanceConfig>| {
        resolve_provider_instance_enabled(
            driver,
            config.and_then(|config| config.enabled),
            config.and_then(|config| config.config.as_ref()),
        )
    };
    let mut accounts: Vec<(&str, Option<&ProviderInstanceConfig>)> = instances
        .iter()
        .filter(|(_, config)| config.driver.as_str() == driver && on(Some(config)))
        .map(|(id, config)| (id.as_str(), Some(config)))
        .collect();
    if !instances.keys().any(|id| id.as_str() == driver) && on(None) {
        accounts.push((driver, None));
    }
    accounts.sort_by_key(|(id, _)| *id != driver);
    let mut seen = HashSet::new();
    accounts
        .into_iter()
        .filter_map(|(instance, config)| {
            let path = Account { config, places }.sessions(source).ok()?;
            seen.insert(folders::identity(&path)).then(|| Home {
                instance: instance.to_owned(),
                path,
            })
        })
        .collect()
}
