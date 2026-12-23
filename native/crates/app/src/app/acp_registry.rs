//! The ACP Registry in the wizard that adds a provider: the search, and preparing the agent that
//! was picked.

use std::time::Duration;

use rune::{TextEdit, WakeKey};
use talia_native_client::acp_registry::{self, Agent};
use talia_native_client::commits::refusal_words;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal};

use super::Main;

/// Wakes the window when a search is to be sent.
pub(crate) const WAKE: WakeKey = WakeKey::new(170);
const SEARCH_AFTER: Millis = 300;
/// Preparing an agent may download it.
const PREPARE_WITHIN: Duration = Duration::from_secs(600);
const NOT_PREPARED: &str = "The ACP could not be prepared.";

/// The registry as far as the open wizard knows it.
#[derive(Default)]
pub struct Registry {
    pub search: TextEdit,
    /// The last list the server answered with; none before the first.
    pub agents: Option<Vec<Agent>>,
    pub searching: bool,
    pub search_error: Option<String>,
    asked: Option<String>,
    sent: u64,
    due: Option<Millis>,
    /// The agent the server is preparing.
    pub preparing: Option<String>,
    pub prepare_error: Option<String>,
    pub picked: Option<Agent>,
}

impl Main {
    /// Whether an administrator's policy leaves the registry's driver.
    #[must_use]
    pub fn registry_allowed(&self) -> bool {
        let config = self.server_config().value();
        let allowed = &config["managedPolicy"]["limits"]["providers"]["allowedDrivers"];
        allowed
            .as_array()
            .is_none_or(|all| all.iter().any(|one| one == acp_registry::DRIVER))
    }

    /// The wizard itself, for a picture of it.
    pub(crate) fn adding_mut(&mut self) -> Option<&mut super::providers::Adding> {
        self.providers.adding.as_mut()
    }

    /// The registry's search field.
    pub fn registry_search_mut(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.providers.adding.as_mut()?.registry.search)
    }

    /// Whether an instance of the agent is in the settings already.
    #[must_use]
    pub fn registry_added(&self, agent: &str) -> bool {
        let settings = &self.server_config().value()["settings"];
        settings["providerInstances"]
            .as_object()
            .is_some_and(|all| acp_registry::added(all, agent))
    }

    /// The open wizard's registry, if it is the opening `number` of it.
    fn registry_of(&mut self, number: u64) -> Option<&mut Registry> {
        let adding = self.providers.adding.as_mut()?;
        (adding.number == number).then_some(&mut adding.registry)
    }

    /// Sends what is in the search field; `again` asks even when that was asked before.
    pub(super) fn search_registry(&mut self, again: bool) {
        if !self.registry_allowed() {
            return;
        }
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        let number = adding.number;
        let registry = &mut adding.registry;
        let query = registry.search.text.to_string().trim().to_owned();
        if !again && registry.asked.as_deref() == Some(&query) {
            return;
        }
        let payload = acp_registry::search(&query);
        registry.asked = Some(query);
        registry.searching = true;
        registry.search_error = None;
        registry.sent += 1;
        let sent = registry.sent;
        self.call(
            Call::read(acp_registry::SEARCH, payload),
            move |main, answer| {
                let Some(registry) = main.registry_of(number).filter(|one| one.sent == sent) else {
                    return;
                };
                registry.searching = false;
                match answer {
                    Ok(value) => registry.agents = Some(acp_registry::agents(&value)),
                    Err(refusal) => {
                        registry.search_error = Some(refusal_words(&refusal));
                        // The same words ask again.
                        registry.asked = None;
                    }
                }
            },
        );
    }

    /// The search field was typed in: when its words are to be sent, if they are new.
    pub fn registry_typed(&mut self, now: Millis) -> Option<Millis> {
        let registry = &mut self.providers.adding.as_mut()?.registry;
        registry.prepare_error = None;
        let same = registry.asked.as_deref() == Some(registry.search.text.trim());
        registry.due = (!same).then_some(now + SEARCH_AFTER);
        registry.due
    }

    /// Return in the search field sends it at once.
    pub fn submit_registry_search(&mut self) {
        if let Some(adding) = &mut self.providers.adding {
            adding.registry.due = None;
            adding.registry.prepare_error = None;
        }
        self.search_registry(true);
    }

    /// True when the search was sent because its wait is over.
    pub(super) fn registry_tick(&mut self, now: Millis) -> bool {
        let Some(adding) = &mut self.providers.adding else {
            return false;
        };
        let due = adding.registry.due.is_some_and(|due| due <= now);
        if due {
            adding.registry.due = None;
            self.search_registry(false);
        }
        due
    }

    /// Has the server prepare the agent; the wizard goes on with it when that worked.
    pub fn pick_agent(&mut self, agent: &Agent) {
        if !self.registry_allowed() || self.registry_added(&agent.id) {
            return;
        }
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        if adding.saving || adding.registry.preparing.is_some() {
            return;
        }
        let number = adding.number;
        adding.registry.preparing = Some(agent.id.clone());
        adding.registry.prepare_error = None;
        let payload = serde_json::json!({"agentId": agent.id});
        let agent = agent.clone();
        self.call(
            Call::change(acp_registry::PREPARE, payload).within(PREPARE_WITHIN),
            move |main, answer| main.agent_prepared(number, agent, answer),
        );
    }

    fn agent_prepared(
        &mut self,
        number: u64,
        agent: Agent,
        answer: Result<serde_json::Value, Refusal>,
    ) {
        let taken = talia_native_client::providers::taken(self.server_config());
        // The wizard may have been closed, and another opened.
        let Some(adding) = self.providers.adding.as_mut() else {
            return;
        };
        if adding.number != number {
            return;
        }
        adding.registry.preparing = None;
        match answer {
            Ok(value) => adding.take_agent(agent.prepared(&value), &taken),
            Err(refusal) => {
                let words = refusal_words(&refusal);
                adding.registry.prepare_error = Some(if words.trim().is_empty() {
                    NOT_PREPARED.to_owned()
                } else {
                    words
                });
            }
        }
    }
}
