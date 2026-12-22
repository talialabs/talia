//! `t3_workflow_stop` (`OrchestratorMcpService`, `stopWorkflow`): stops a
//! workflow that Claude runs in a thread, and only the workflow.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use talia_app::Want;
use talia_kernel::{ClaudeWorkflows, WorkflowStopRefusal};
use talia_model::{NodeId, ThreadId};
use talia_provider::McpCapability;

use super::{Services, output};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::id_argument;

pub(super) struct WorkflowStop {
    pub services: Arc<Services>,
    pub workflows: Want<dyn ClaudeWorkflows>,
}

fn refused(reason: WorkflowStopRefusal) -> ToolError {
    let (code, message) = match reason {
        WorkflowStopRefusal::NotRunning => {
            ("invalid_request", "This workflow is no longer running.")
        }
        WorkflowStopRefusal::Unsupported => {
            ("invalid_request", "This provider cannot stop a workflow.")
        }
        WorkflowStopRefusal::Unavailable => (
            "orchestration_error",
            "This workflow has no live provider task.",
        ),
        WorkflowStopRefusal::StopFailed => ("orchestration_error", "Failed to stop the workflow."),
    };
    ToolError::orchestrator(code, message)
}

#[async_trait]
impl Tool for WorkflowStop {
    fn is_available(&self) -> bool {
        self.workflows.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let named = id_argument(&call.arguments, "threadId").unwrap_or_default();
        let subagent = id_argument(&call.arguments, "subagentId").unwrap_or_default();
        self.services
            .writing_caller(&call.caller, Some(named))
            .await?;
        if !call.caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This MCP credential does not grant orchestration capabilities.",
            ));
        }
        let Some(workflows) = self.workflows.get() else {
            return Err(refused(WorkflowStopRefusal::Unavailable));
        };
        // What is no id names no thread and no workflow.
        let thread = ThreadId::try_from(named.to_owned())
            .map_err(|_| refused(WorkflowStopRefusal::Unavailable))?;
        let subagent = NodeId::try_from(subagent.to_owned())
            .map_err(|_| refused(WorkflowStopRefusal::NotRunning))?;
        workflows.stop(&thread, &subagent).await.map_err(refused)?;
        Ok(output("t3_workflow_stop", &json!({})))
    }
}
