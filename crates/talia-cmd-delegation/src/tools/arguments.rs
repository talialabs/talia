//! What the tools are called with (`packages/contracts/src/orchestratorMcp.ts`).
//! The endpoint has checked it against the input schema, so what does not fit
//! here is an error of this server.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_contracts::{EnvironmentId, ProviderOptionSelection, TrimmedNonEmptyString};
use talia_kernel::AgentToolFailure;
use talia_model::*;

use super::internal;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    pub provider_instance_id: Option<ProviderInstanceId>,
    pub driver_kind: Option<ProviderDriverKind>,
    pub model: Option<TrimmedNonEmptyString>,
    options: Option<Value>,
    pub environment_id: Option<EnvironmentId>,
    pub project_id: Option<ProjectId>,
}

impl Target {
    pub fn read(value: Value) -> Result<Self, AgentToolFailure> {
        decode(value)
    }

    /// Written as a list, or as an object with the ids as keys.
    pub fn options(&self) -> Result<Option<Vec<ProviderOptionSelection>>, AgentToolFailure> {
        let options = match &self.options {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Object(record)) => { record.iter() }
                .map(|(id, value)| json!({ "id": id, "value": value }))
                .collect(),
            Some(list) => list.clone(),
        };
        decode(options).map(Some)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Isolation {
    Shared,
    Worktree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Async,
    Wait,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DelegateTask {
    pub task: TrimmedNonEmptyString,
    target: Option<Value>,
    pub title: Option<TrimmedNonEmptyString>,
    pub role: Option<String>,
    pub isolation: Option<Isolation>,
    pub mode: Option<Mode>,
    pub timeout_ms: Option<f64>,
    pub client_request_id: Option<TrimmedNonEmptyString>,
    runtime_mode: Option<Value>,
    interaction_mode: Option<Value>,
}

impl DelegateTask {
    pub fn read(arguments: Map<String, Value>) -> Result<Self, AgentToolFailure> {
        decode(Value::Object(arguments))
    }

    /// Some providers send the whole object as JSON text.
    pub fn target(&self) -> Result<Option<Target>, AgentToolFailure> {
        match &self.target {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => serde_json::from_str(text).map(Some).map_err(internal),
            Some(target) => decode(target.clone()).map(Some),
        }
    }

    /// `None` to inherit.
    pub fn runtime_mode(&self) -> Result<Option<RuntimeMode>, AgentToolFailure> {
        mode(self.runtime_mode.as_ref())
    }

    pub fn interaction_mode(&self) -> Result<Option<ProviderInteractionMode>, AgentToolFailure> {
        mode(self.interaction_mode.as_ref())
    }
}

fn mode<T: DeserializeOwned>(sent: Option<&Value>) -> Result<Option<T>, AgentToolFailure> {
    match sent {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(mode)) if mode == "inherit" => Ok(None),
        Some(mode) => decode(mode.clone()).map(Some),
    }
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, AgentToolFailure> {
    serde_json::from_value(value).map_err(internal)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CancelTask {
    pub task_id: NodeId,
    pub reason: Option<String>,
    pub client_request_id: Option<TrimmedNonEmptyString>,
}

impl CancelTask {
    pub fn read(arguments: Map<String, Value>) -> Result<Self, AgentToolFailure> {
        decode(Value::Object(arguments))
    }
}
