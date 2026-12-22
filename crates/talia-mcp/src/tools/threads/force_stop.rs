//! `t3_thread_force_stop` (`OrchestratorMcpService.forceStopThread`): for a
//! client from outside, to end a run that ignored Stop.

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::Want;
use talia_kernel::{ForceStopRefusal, ThreadForceStop};
use talia_model::{RunId, ThreadId};
use talia_provider::McpCapability;

use super::{Services, output};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{id_argument, unavailable};

pub(super) struct ForceStop {
    pub services: Arc<Services>,
    pub stops: Want<dyn ThreadForceStop>,
}

#[async_trait]
impl Tool for ForceStop {
    fn is_available(&self) -> bool {
        self.stops.get().is_some() && self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let caller = &call.caller;
        let named = id_argument(&call.arguments, "threadId").unwrap_or_default();
        services.writing_caller(caller, Some(named)).await?;
        let denied = |message| ToolError::orchestrator("capability_denied", message);
        if caller.thread_id().is_some() {
            return Err(denied("Force stop requires an external MCP client."));
        }
        if !caller.may(McpCapability::Orchestration) {
            let message = "This MCP credential does not grant orchestration capabilities.";
            return Err(denied(message));
        }
        let id = match ThreadId::try_from(named.to_owned()) {
            Ok(id) if services.shell(named).await.map_err(unavailable)?.is_some() => id,
            _ => {
                let message = format!("Thread {named} was not found.");
                return Err(services.not_found(caller, named, &message).await);
            }
        };
        let run = id_argument(&call.arguments, "runId").unwrap_or_default();
        let run = RunId::try_from(run.to_owned()).map_err(unavailable)?;
        let stops = self.stops.get();
        let stops = stops.ok_or_else(|| unavailable("no force stop"))?;
        let stopped = stops.force_stop(id, run).await;
        let stopped = stopped.map_err(|refusal| match refusal {
            ForceStopRefusal::Superseded(message) => {
                ToolError::orchestrator("thread_not_interruptible", message)
            }
            ForceStopRefusal::Failed(message) => {
                ToolError::orchestrator("orchestration_error", message)
            }
        })?;
        Ok(output("t3_thread_force_stop", &stopped))
    }
}
