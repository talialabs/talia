//! `t3_submit_output` (`submitRunOutput` of `ThreadManagementService`): the
//! calling turn hands in the result its message asked for.
//!
//! Upstream first answers a retried command from its receipt. Every call here
//! is a command of its own, so there is nothing to replay.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{DispatchOptions, RecordFilter};
use talia_model::{
    Command, CommandId, InternalCommand, RecordField, Run, RunId, RunStatus, ThreadId,
};

use super::{Services, output};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::unavailable;

const NOT_ASKED: &str = "This turn was not asked for a result. Reply in your message instead.";

pub(super) struct Submit {
    pub services: Arc<Services>,
}

#[async_trait]
impl Tool for Submit {
    fn is_available(&self) -> bool {
        self.services.reads.get().is_some() && self.services.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        services.acting_caller(&call.caller).await?;
        let thread = call.caller.thread_id();
        let thread = thread.ok_or_else(|| unavailable("no calling thread"))?;
        let Some((run_id, schema)) = services.asked_run(thread).await? else {
            return Err(refused(NOT_ASKED));
        };
        let text = call.arguments.get("json").and_then(Value::as_str);
        let text = text.unwrap_or_default().to_owned();
        let checked = tokio::task::spawn_blocking(move || talia_run_output::check(&schema, &text));
        let value = match checked.await.map_err(unavailable)? {
            Ok(value) => value,
            Err(rejection) => return Err(refused(rejection.text())),
        };
        services.submit(thread, run_id.clone(), value).await?;
        Ok(output("t3_submit_output", &json!({ "runId": run_id })))
    }
}

fn refused(message: impl Into<String>) -> ToolError {
    ToolError::orchestrator("invalid_request", message)
}

fn schema(run: &Run) -> Option<Value> {
    let schema = run.output_schema.as_ref().and_then(Option::as_ref);
    schema.map(|schema| json!(schema))
}

impl Services {
    /// The run a result of the calling turn goes to, and the schema to check it
    /// against. A turn that ended without its result still owes it: the agent
    /// may have ended it to wait for something, and answer from the turn that
    /// woke it.
    async fn asked_run(&self, thread: &ThreadId) -> Result<Option<(RunId, Value)>, ToolError> {
        let reads = self.reads()?;
        let found = reads.thread_records(thread, &[RecordField::Runs], RecordFilter::default());
        let runs = found.await.map_err(unavailable)?.runs;
        let active = { runs.iter() }
            .filter(|run| talia_rules::is_active_run(run))
            .max_by_key(|run| run.ordinal);
        let Some(active) = active else {
            return Ok(None);
        };
        if let Some(schema) = schema(active) {
            return Ok(Some((active.id.clone(), schema)));
        }
        // Only the newest started run asked for a result can owe it, and only
        // while the agent's conversation still reaches it.
        let asked = { runs.iter() }
            .filter(|run| {
                run.output_schema.as_ref().is_some_and(Option::is_some)
                    && run.status != RunStatus::Queued
                    && !talia_rules::cancelled_before_start(run)
            })
            .max_by_key(|run| run.ordinal);
        let owing = asked.filter(|run| {
            run.status == RunStatus::Completed && run.output.as_ref().is_none_or(Option::is_none)
        });
        let Some(owing) = owing else {
            return Ok(None);
        };
        let cleared =
            |run: &Run| run.fresh_context == Some(Some(true)) && run.ordinal > owing.ordinal;
        if runs.iter().any(cleared) {
            let fields = [RecordField::Runs, RecordField::TurnItems];
            let full = reads.thread_records(thread, &fields, RecordFilter::default());
            let full = full.await.map_err(unavailable)?;
            if talia_rules::context_boundary_ordinal(&full) > owing.ordinal {
                return Ok(None);
            }
        }
        Ok(schema(owing).map(|schema| (owing.id.clone(), schema)))
    }

    async fn submit(
        &self,
        thread: &ThreadId,
        run_id: RunId,
        value: Value,
    ) -> Result<(), ToolError> {
        let command_id = CommandId::new(self.new_command_id()).map_err(unavailable)?;
        let command = InternalCommand::RunOutputSubmit {
            command_id,
            thread_id: thread.clone(),
            run_id,
            value,
        };
        let dispatcher = self.dispatcher.get();
        let dispatcher = dispatcher.ok_or_else(|| unavailable("no dispatcher"))?;
        let command = Command::Internal(Box::new(command));
        let dispatched = dispatcher.dispatch(command, DispatchOptions::default());
        dispatched.await.map_err(unavailable)?;
        Ok(())
    }
}
