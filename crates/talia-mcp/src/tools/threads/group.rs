//! `t3_thread_group` (`mcp/toolkits/thread/handlers.ts`): a thread's place in
//! a group of the sidebar. Renaming is grouping the thread again under the same
//! id, and a group ends when its last thread leaves it.

use std::sync::Arc;

use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{id_argument, unavailable};
use async_trait::async_trait;
use serde_json::{Map, Value, json};

pub(super) struct Group {
    pub services: Arc<Services>,
}

#[async_trait]
impl Tool for Group {
    fn is_available(&self) -> bool {
        self.services.reads.get().is_some() && self.services.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.set(&call.caller, &call.arguments).await
    }
}

fn refused(code: &str, message: impl Into<String>) -> ToolError {
    ToolError::orchestrator(code, message.into())
}

impl Group {
    async fn set(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        services.only_here(arguments).await?;
        let named = id_argument(arguments, "threadId");
        let calling = services.writing_caller(caller, named).await?;
        if !caller.thread_groups {
            return Err(refused(
                "capability_denied",
                "Thread groups is off on this machine. The user can turn it on in its Settings → Labs.",
            ));
        }
        let (_, thread) = services.thread(caller, named).await?;
        let current = thread.group.flatten();
        let current = current.map(serde_json::to_value);
        let current = current.transpose().map_err(unavailable)?;
        let mut command = json!({
            "type": "thread.group.set",
            "commandId": services.new_command_id(),
            "threadId": thread.id,
            "group": null,
        });
        if arguments.get("action").and_then(Value::as_str) == Some("group") {
            let Some(mut group) = arguments.get("group").cloned() else {
                return Err(refused(
                    "invalid_request",
                    "group requires `group` with an id and name.",
                ));
            };
            // Repeating a call, or renaming the thread's own group, is safe.
            // Moving is the user's call.
            if let Some(current) = &current {
                if current["id"] != group["id"] {
                    let text = |key: &str| current[key].as_str().unwrap_or_default();
                    return Err(refused(
                        "invalid_request",
                        format!(
                            "Thread is already in the group \"{}\" ({}). Use ungroup first to move it.",
                            text("name"),
                            text("id")
                        ),
                    ));
                }
                if group.get("icon").is_none()
                    && let Some(icon) = current.get("icon").filter(|icon| !icon.is_null())
                {
                    group["icon"] = icon.clone();
                }
            }
            command["group"] = group;
            command["expectedGroup"] = current.unwrap_or_default();
        }
        let dispatched = services.dispatch(&calling, command).await?;
        Ok(output(
            "t3_thread_group",
            &json!({ "sequence": dispatched.sequence }),
        ))
    }
}
