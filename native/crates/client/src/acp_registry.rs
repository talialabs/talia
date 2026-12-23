//! The ACP Registry in "Add provider": search it, have the server prepare an agent, and save an
//! instance of it (the web app's `AcpRegistrySearchStep` and `AddProviderInstanceDialog`).

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use url::Url;

pub const SEARCH: &str = "server.searchAcpRegistry";
pub const PREPARE: &str = "server.prepareAcpRegistryAgent";
pub const DRIVER: &str = "acpRegistry";
const MAX_AGENTS: u32 = 512;
pub const QUERY_MAX: usize = 120;
/// Where the registry keeps its icons; an icon from anywhere else is not saved.
const ICONS: &str = "cdn.agentclientprotocol.com";
/// Registry agents that have a provider of their own, which the search leaves out
/// (`providerClients`).
const OWN_PROVIDER: &[&str] = &[
    "codex-acp",
    "claude-acp",
    "antigravity-acp",
    "cursor",
    "grok-build",
    "opencode",
    "opencode-v2",
    "pi-acp",
];

/// An agent the registry offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// `binary`, `npx` or `uvx`.
    pub distribution: String,
    pub website: Option<String>,
    pub repository: Option<String>,
    pub icon: Option<String>,
}

impl Agent {
    fn read(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        let filled = |key: &str| text(key).filter(|one| !one.is_empty());
        Some(Self {
            id: filled("id")?,
            name: filled("name")?,
            version: text("version").unwrap_or_default(),
            description: text("description").unwrap_or_default(),
            distribution: text("distribution").unwrap_or_default(),
            website: filled("website"),
            repository: filled("repository"),
            icon: filled("icon"),
        })
    }

    /// The page that tells about the agent: its website, else its repository.
    #[must_use]
    pub fn about(&self) -> Option<&str> {
        self.website.as_deref().or(self.repository.as_deref())
    }

    /// The agent as the server prepared it (`applyAcpRegistryPrepareResult`).
    #[must_use]
    pub fn prepared(mut self, answer: &Value) -> Self {
        let take = |key: &str, field: &mut String| {
            if let Some(value) = answer[key].as_str() {
                value.clone_into(field);
            }
        };
        take("agentId", &mut self.id);
        take("version", &mut self.version);
        take("distribution", &mut self.distribution);
        self
    }

    /// What an instance of the agent keeps as its configuration.
    #[must_use]
    pub fn config(&self) -> Value {
        let mut config = json!({"agentId": self.id, "distribution": "auto"});
        if let Some(icon) = self.icon.as_deref().and_then(official_icon) {
            config["registryIconUrl"] = icon.into();
        }
        config
    }
}

/// `resolveOfficialAcpRegistryIconUrl`.
pub(crate) fn official_icon(icon: &str) -> Option<String> {
    let url = Url::parse(icon).ok()?;
    let plain = url.port().is_none() && url.username().is_empty() && url.password().is_none();
    let own = url.scheme() == "https" && url.host_str() == Some(ICONS) && plain;
    own.then(|| url.into())
}

/// Where the icon of an agent is (`resolveProviderInstanceAcpRegistryIconUrl`): the address it
/// came with, if it is the registry's own, else the one the registry has for its id.
#[must_use]
pub fn icon_url(icon: Option<&str>, agent: Option<&str>) -> Option<String> {
    icon.and_then(official_icon).or_else(|| {
        let agent = agent?;
        let plain = |one: char| one.is_ascii_lowercase() || one.is_ascii_digit();
        let good = agent.starts_with(plain)
            && agent.chars().all(|one| plain(one) || "._-".contains(one));
        good.then(|| format!("https://{ICONS}/registry/v1/latest/{agent}.svg"))
    })
}

/// Where the icon of a provider of the server's `config` is; none for one that is not an agent of
/// the registry (`deriveProviderInstanceEntries`, `applyProviderInstanceBranding`).
#[must_use]
pub fn instance_icon(config: &Value, instance: &str) -> Option<String> {
    let providers = config["providers"].as_array()?;
    let provider = providers.iter().find(|one| one["instanceId"] == instance)?;
    if provider["driver"] != DRIVER {
        return None;
    }
    let mut icon = provider["iconUrl"].as_str();
    let mut agent = None;
    if let Some(own) = config["settings"]["providerInstances"].get(instance) {
        let own = &own["config"];
        if own["source"] == "local" {
            return None;
        }
        let said = |key: &str| {
            let said = own[key].as_str().map(str::trim);
            said.filter(|said| !said.is_empty())
        };
        agent = said("agentId");
        icon = said("registryIconUrl").or(icon);
    }
    icon_url(icon, agent)
}

/// The payload of [`SEARCH`]: without words, the whole registry.
#[must_use]
pub fn search(query: &str) -> Value {
    let query: String = query.trim().chars().take(QUERY_MAX).collect();
    let query = query.trim();
    if query.is_empty() {
        json!({"query": "", "limit": MAX_AGENTS})
    } else {
        json!({"query": query})
    }
}

/// The agents of the server's answer that the dialog lists.
#[must_use]
pub fn agents(answer: &Value) -> Vec<Agent> {
    let all = answer["agents"].as_array().into_iter().flatten();
    all.filter_map(Agent::read)
        .filter(|agent| !OWN_PROVIDER.contains(&agent.id.as_str()))
        .collect()
}

/// Whether an instance of `instances` (the settings' `providerInstances`) is the agent already
/// (`isConfiguredAcpRegistryAgent`).
#[must_use]
pub fn added(instances: &Map<String, Value>, agent: &str) -> bool {
    instances.values().any(|instance| {
        let config = &instance["config"];
        instance["driver"] == DRIVER && config["source"] != "local" && config["agentId"] == agent
    })
}

/// The id offered for an instance named `label`; empty when the name has no letter or digit.
#[must_use]
pub fn instance_id(label: &str, taken: &BTreeSet<String>) -> String {
    let word = crate::providers::slug(label);
    if word.is_empty() {
        return String::new();
    }
    let base = format!("{DRIVER}_{word}");
    crate::providers::free(base, taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Value {
        let recorded = include_str!("../tests/upstream/expected/acp_registry.json");
        serde_json::from_str(recorded).unwrap()
    }

    fn agent(value: &Value) -> Agent {
        Agent::read(value).unwrap()
    }

    #[test]
    fn the_search_and_what_it_lists_are_the_web_apps() {
        let expected = expected();
        for one in expected["searches"].as_array().unwrap() {
            let query = one["query"].as_str().unwrap();
            assert_eq!(search(query), one["payload"], "{query:?}");
        }
        let mut own: Vec<&str> = OWN_PROVIDER.to_vec();
        own.sort_unstable();
        let mut theirs: Vec<&str> = expected["own"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        theirs.sort_unstable();
        assert_eq!(own, theirs);
        let instances = expected["instances"].as_object().unwrap();
        for one in expected["added"].as_array().unwrap() {
            let id = one["id"].as_str().unwrap();
            assert_eq!(added(instances, id), one["added"] == true, "{id}");
        }
    }

    #[test]
    fn a_prepared_agent_has_the_web_apps_id_and_configuration() {
        let expected = expected();
        for one in expected["prepared"].as_array().unwrap() {
            let agent = agent(&one["agent"]);
            let taken = one["taken"].as_array().unwrap();
            let taken = taken.iter().filter_map(Value::as_str).map(str::to_owned);
            let id = instance_id(&agent.name, &taken.collect());
            assert_eq!(id, one["id"], "{}", agent.id);
            assert_eq!(agent.config(), one["config"], "{}", agent.id);
        }
        let applied = &expected["applied"];
        let after = agent(&applied["agent"]).prepared(&applied["answer"]);
        assert_eq!(after, agent(&applied["agentAfter"]));
    }

    #[test]
    fn an_agents_icon_is_where_the_web_app_looks_for_it() {
        let expected = expected();
        for one in expected["icons"].as_array().unwrap() {
            let snapshot = &one["snapshot"];
            let id = snapshot["instanceId"].as_str().unwrap();
            let config = json!({"providers": [snapshot], "settings": one["settings"]});
            let got = instance_icon(&config, id);
            assert_eq!(json!(got), one["url"], "{one}");
        }
        for one in expected["listed"].as_array().unwrap() {
            let got = icon_url(one["icon"].as_str(), one["id"].as_str());
            assert_eq!(json!(got), one["url"], "{one}");
        }
    }

    #[test]
    fn a_search_answer_leaves_out_agents_with_a_provider_of_their_own() {
        let answer = json!({"agents": [
            {"id": "codex-acp", "name": "Codex", "website": null},
            {"id": "goose", "name": "Goose", "website": null, "repository": "https://a.example"},
        ]});
        let listed = agents(&answer);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].about(), Some("https://a.example"));
    }
}
