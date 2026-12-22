//! `t3_thread_transfer`: a thread's context forked into a new thread, merged
//! back into a related one, or the transfers it has.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_kernel::RecordFilter;
use talia_model::RecordField;

use super::launch::first_line;
use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{id_argument, unavailable};

pub(super) struct Transfer {
    pub services: Arc<Services>,
}

pub(super) fn writes(arguments: &Map<String, Value>) -> bool {
    arguments.get("action").and_then(Value::as_str) != Some("status")
}

#[async_trait]
impl Tool for Transfer {
    fn is_available(&self) -> bool {
        let services = &self.services;
        services.reads.get().is_some() && services.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let answer = match writes(&call.arguments) {
            true => self.move_context(&call.caller, &call.arguments).await?,
            false => self.status(&call.caller, &call.arguments).await?,
        };
        Ok(output("t3_thread_transfer", &answer))
    }
}

impl Transfer {
    async fn status(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let services = &self.services;
        let named = id_argument(arguments, "threadId");
        let (_, thread) = services.thread(caller, named).await?;
        let fields = [RecordField::ContextTransfers];
        let filter = RecordFilter::default();
        let records = services
            .reads()?
            .thread_records(&thread.id, &fields, filter);
        let transfers = records.await.map_err(unavailable)?.context_transfers;
        let transfers: Vec<Value> = transfers
            .iter()
            .map(|transfer| {
                json!({
                    "id": transfer.id,
                    "sourceThreadId": transfer.source_thread_id,
                    "targetThreadId": transfer.target_thread_id,
                    "status": transfer.status,
                })
            })
            .collect();
        Ok(json!({ "transfers": transfers }))
    }

    async fn move_context(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let services = &self.services;
        let named = id_argument(arguments, "threadId");
        let into = id_argument(arguments, "targetThreadId");
        // Both threads it names have to be ones the caller may write to.
        let calling = services.writing_caller(caller, named).await?;
        if let Some(into) = into {
            services.writing_caller(caller, Some(into)).await?;
        }
        let (_, thread) = services.thread(caller, named).await?;
        let point = arguments.get("sourcePoint").cloned();
        let point = point.unwrap_or_else(|| json!({ "type": "latest_stable" }));
        let command_id = services.new_command_id();
        let (kind, target) = match arguments.get("action").and_then(Value::as_str) {
            Some("merge_back") => {
                let into = into.ok_or_else(|| {
                    ToolError::orchestrator(
                        "invalid_request",
                        "This action needs `targetThreadId`.",
                    )
                })?;
                services.thread(caller, Some(into)).await?;
                ("thread.merge_back", into.to_owned())
            }
            _ => ("thread.fork", format!("{command_id}:fork")),
        };
        let mut command = json!({
            "type": kind,
            "commandId": command_id,
            "sourceThreadId": thread.id,
            "targetThreadId": target,
            "sourcePoint": point,
            "createdBy": "agent",
            "creationSource": "mcp",
        });
        let title = arguments.get("title").and_then(Value::as_str);
        if kind == "thread.fork"
            && let Some(title) = title.and_then(first_line)
        {
            command["title"] = json!(title);
        }
        let dispatched = services.dispatch(&calling, command).await?;
        Ok(json!({ "sequence": dispatched.sequence, "targetThreadId": target }))
    }
}
