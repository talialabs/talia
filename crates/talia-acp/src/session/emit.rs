//! Builds the records of a turn and queues them as events.

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_model::*;
use talia_prims::js::encode_uri_component;
use talia_provider::{AdapterError, AdapterEvent};

/// Whose records these are.
#[derive(Debug, Clone)]
pub(crate) struct Names {
    pub driver: ProviderDriverKind,
    pub instance: ProviderInstanceId,
    /// Item ids that name the instance too (`itemIdentityVersion: 2`).
    pub scoped: bool,
}

impl Names {
    fn scope(&self, native: &str) -> String {
        if !self.scoped {
            return native.to_owned();
        }
        let instance = self.instance.as_str();
        let instance = encode_uri_component(instance).unwrap_or_else(|_| instance.to_owned());
        format!("provider-instance:{instance}:{native}")
    }

    pub fn node(&self, native: &str) -> NodeId {
        derive::node_from_provider_item(&self.driver, &self.scope(native))
    }

    pub fn message(&self, native: &str) -> MessageId {
        derive::message_from_provider_item(&self.driver, &self.scope(native))
    }

    pub fn item(&self, native: &str) -> TurnItemId {
        derive::turn_item_from_provider_item(&self.driver, &self.scope(native))
    }

    pub fn turn(&self, native: &str) -> ProviderTurnId {
        derive::provider_turn(&self.driver, &self.scope(native))
    }

    pub fn native(&self, id: &str, strength: &str) -> Value {
        json!({"driver": self.driver, "nativeId": id, "strength": strength})
    }
}

/// A record of the contract from its JSON. A key left out here is left out when
/// the record is written, as upstream does.
pub(crate) fn record<T: DeserializeOwned>(
    driver: &ProviderDriverKind,
    value: Value,
) -> Result<T, AdapterError> {
    let read = talia_contracts::stored::as_written(|| serde_json::from_value(value));
    read.map_err(|error| AdapterError::Protocol {
        driver: driver.clone(),
        detail: "Failed to build a provider record".to_owned(),
        reason: None,
        payload: None,
        cause: Some(Arc::new(error)),
    })
}

/// Where the events of one step go.
pub(crate) struct Emit<'a> {
    pub names: &'a Names,
    pub now: Timestamp,
    pub out: &'a mut Vec<AdapterEvent>,
}

impl Emit<'_> {
    fn read<T: DeserializeOwned>(&self, value: Value) -> Option<Box<T>> {
        match record(&self.names.driver, value) {
            Ok(record) => Some(Box::new(record)),
            Err(error) => {
                let error: &dyn std::error::Error = &error;
                tracing::error!(
                    error,
                    cause = error.source(),
                    "dropped a record of an ACP turn"
                );
                None
            }
        }
    }

    pub fn node(&mut self, value: Value) {
        let node = self.read(value).map(AdapterEvent::NodeUpdated);
        self.out.extend(node);
    }

    pub fn subagent(&mut self, value: Value) {
        let subagent = self.read(value);
        let subagent = subagent.map(|subagent| AdapterEvent::SubagentUpdated {
            subagent,
            session_scoped: false,
        });
        self.out.extend(subagent);
    }

    /// A subagent's record that belongs to no turn.
    pub fn session_subagent(&mut self, value: Value) {
        let subagent = self.read(value);
        let subagent = subagent.map(|subagent| AdapterEvent::SubagentUpdated {
            subagent,
            session_scoped: true,
        });
        self.out.extend(subagent);
    }

    pub fn message(&mut self, value: Value) -> Option<Message> {
        let message: Box<Message> = self.read(value)?;
        let copy = (*message).clone();
        self.out.push(AdapterEvent::MessageUpdated(message));
        Some(copy)
    }

    pub fn item(&mut self, value: Value) {
        let item = self.read(value).map(|item| AdapterEvent::TurnItemUpdated {
            item,
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        });
        self.out.extend(item);
    }

    pub fn plan(&mut self, value: Value) {
        let plan = self.read(value).map(AdapterEvent::PlanUpdated);
        self.out.extend(plan);
    }

    pub fn request(&mut self, thread: &ThreadId, value: Value) {
        let request = self.read(value);
        let request = request.map(|request| AdapterEvent::RuntimeRequestUpdated {
            thread: Some(thread.clone()),
            request,
        });
        self.out.extend(request);
    }

    pub fn turn(&mut self, thread: &ThreadId, value: Value) {
        let turn = self.read(value).map(|turn| AdapterEvent::TurnUpdated {
            thread: Some(thread.clone()),
            turn,
            retained_requests: None,
        });
        self.out.extend(turn);
    }

    pub fn thread(&mut self, thread: ProviderThread, session_scoped: bool) {
        self.out.push(AdapterEvent::ThreadUpdated {
            thread: Box::new(thread),
            pending_background_work: None,
            session_scoped,
            retained_native_turn_ids: None,
        });
    }
}
