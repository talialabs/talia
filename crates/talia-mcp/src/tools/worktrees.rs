//! `t3_worktree_handoff`, `t3_worktree_status` and `t3_worktree_list`. What
//! they do is behind `talia_kernel::ThreadWorktrees`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::{ThreadWorktrees, WorktreeHandoff, WorktreeToolError};
use talia_model::RunId;
use talia_prims::ids;
use talia_provider::McpCapability;

use super::access::{Services, id_argument, unavailable};
use super::output;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

#[derive(Clone, Copy)]
pub(super) enum Worktree {
    Handoff,
    Status,
    List,
}

pub(super) struct WorktreeTool {
    pub services: Arc<Services>,
    pub worktrees: Want<dyn ThreadWorktrees>,
    pub tool: Worktree,
}

/// `WorktreeMcpFailure`.
fn refused(error: WorktreeToolError) -> ToolError {
    const TAG: &str = "WorktreeMcpFailure";
    let failure = json!({ "_tag": TAG, "code": error.code, "message": error.message });
    ToolError::returned(TAG, &failure)
}

fn denied(message: &str) -> WorktreeToolError {
    WorktreeToolError {
        code: "capability_denied",
        message: message.to_owned(),
    }
}

#[async_trait]
impl Tool for WorktreeTool {
    fn is_available(&self) -> bool {
        self.worktrees.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let worktrees = self
            .worktrees
            .get()
            .ok_or_else(|| unavailable("no worktrees"))?;
        let caller = &call.caller;
        let own = &caller.grant.thread_id;
        let may = caller.may(McpCapability::Worktree);
        let no_capability = "This MCP credential does not grant worktree capabilities.";
        match self.tool {
            Worktree::Handoff => {
                let calling = self.services.writing_caller(caller, None).await?;
                if !may {
                    return Err(refused(denied(no_capability)));
                }
                let text = |key: &str| {
                    let value = call.arguments.get(key).and_then(Value::as_str);
                    value.map(str::to_owned)
                };
                let flag = |key: &str| call.arguments.get(key).and_then(Value::as_bool);
                let id = self.services.new_id();
                let part = |kind: &str, operation: &str| {
                    ids::join(kind, &[caller.grant.credential_id.as_str(), operation, &id])
                };
                let active = calling.shell.get("activeRunId").and_then(Value::as_str);
                let active = active.and_then(|run| RunId::try_from(run.to_owned()).ok());
                let handoff = WorktreeHandoff {
                    thread_id: own.clone(),
                    command_id: part("command:mcp", "worktree-handoff"),
                    message_id: part("message:mcp", "worktree-continuation"),
                    branch: text("branch").unwrap_or_default(),
                    base_ref: text("baseRef"),
                    start_from_origin: flag("startFromOrigin"),
                    run_setup_script: flag("runSetupScript") != Some(false),
                    continuation_prompt: text("continuationPrompt"),
                    resume_run_id: active,
                };
                let result = worktrees.handoff(handoff).await.map_err(refused)?;
                Ok(output("t3_worktree_handoff", &result))
            }
            Worktree::Status => {
                if !may {
                    return Err(refused(denied(no_capability)));
                }
                let result = worktrees.status(own).await.map_err(refused)?;
                Ok(output("t3_worktree_status", &result))
            }
            Worktree::List => {
                if !may {
                    let message = "This credential cannot inspect worktrees.";
                    return Err(ToolError::orchestrator("capability_denied", message));
                }
                self.services.only_here(&call.arguments).await?;
                let named = id_argument(&call.arguments, "threadId");
                let (_, thread) = self.services.thread(caller, named).await?;
                let mut query = call.arguments.clone();
                query.remove("environmentId");
                query.remove("threadId");
                let result = worktrees.refs(&thread.id, query).await;
                let result =
                    result.map_err(|error| ToolError::orchestrator(error.code, error.message))?;
                Ok(output("t3_worktree_list", &result))
            }
        }
    }
}
