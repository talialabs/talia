//! `t3_thread_update` (`ThreadMetadataMcpService`): a thread's title.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_prims::{ids, js};
use talia_provider::McpCapability;

use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{DispatchFailure, id_argument, unavailable};

pub(super) struct Update {
    pub services: Arc<Services>,
}

#[async_trait]
impl Tool for Update {
    fn is_available(&self) -> bool {
        let services = &self.services;
        services.reads.get().is_some() && services.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.update(&call.caller, &call.arguments).await
    }
}

/// `firstLineTitle`
fn first_line(title: &str) -> Option<&str> {
    title
        .split(['\r', '\n', '\u{2028}', '\u{2029}'])
        .map(js::trim)
        .find(|line| !line.is_empty())
}

impl Update {
    async fn update(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        services.only_here(arguments).await?;
        let named = id_argument(arguments, "threadId");
        let calling = services.writing_caller(caller, named).await?;
        if !caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This MCP credential does not grant orchestration capabilities.",
            ));
        }
        let id = named.unwrap_or(caller.grant.thread_id.as_str());
        if services.shell(id).await.map_err(unavailable)?.is_none() {
            let message = format!("Thread {id} was not found.");
            return Err(services.not_found(id, &message).await);
        }
        let action = arguments.get("action").and_then(Value::as_str);
        let action = action.unwrap_or_default();
        let key = match id_argument(arguments, "clientRequestId") {
            Some(key) => key.to_owned(),
            None => services.env.get().uuids.v4().to_string(),
        };
        let parts = [
            caller.grant.credential_id.as_str(),
            "thread-update",
            id,
            action,
            &key,
        ];
        let command_id = ids::join("command:mcp", &parts);
        let mut command = json!({
            "type": "thread.metadata.update",
            "commandId": command_id,
            "threadId": id,
        });
        if action == "rename" {
            let title = arguments.get("title").and_then(Value::as_str);
            let title = title.unwrap_or_default();
            command["title"] = json!(first_line(title).unwrap_or(title));
        } else {
            command["regenerateTitle"] = json!(true);
        }
        let dispatched = match services.dispatch(&calling, command).await {
            Ok(dispatched) => dispatched,
            Err(DispatchFailure::Refused(error)) => {
                return Err(ToolError::orchestrator(
                    "orchestration_error",
                    format!("Unable to {action} for thread {id}: {error}"),
                ));
            }
            Err(failure) => return Err(failure.into()),
        };
        let found = services.thread(caller, Some(id)).await?.1;
        let thread = json!(found);
        let held = |key: &str| thread.get(key).cloned().unwrap_or_default();
        let result = json!({
            "threadId": id,
            "action": action,
            "commandId": command_id,
            "sequence": dispatched.sequence,
            "title": held("title"),
            "titleRegeneration": held("titleRegeneration"),
            "linkedPullRequest": held("linkedPullRequest"),
            "updatedAt": held("updatedAt"),
        });
        Ok(output("t3_thread_update", &result))
    }
}
