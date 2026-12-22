//! `delegate_task`, `task_status` and `task_cancel`. What they do is behind
//! `talia_kernel::DelegatedTasks`.

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::Want;
use talia_kernel::{AgentCaller, AgentToolFailure, DelegatedTasks};
use talia_model::NodeId;
use talia_provider::McpCapability;

use super::access::{Services, id_argument, unavailable};
use super::output;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

#[derive(Clone, Copy)]
pub(super) enum Task {
    Delegate,
    Status,
    Cancel,
}

pub(super) struct TaskTool {
    pub services: Arc<Services>,
    pub tasks: Want<dyn DelegatedTasks>,
    pub task: Task,
}

fn refused(failure: AgentToolFailure) -> ToolError {
    ToolError::orchestrator(failure.code, failure.message)
}

#[async_trait]
impl Tool for TaskTool {
    fn is_available(&self) -> bool {
        self.tasks.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let tasks = self.tasks.get().ok_or_else(|| unavailable("no tasks"))?;
        self.services.acting_caller(&call.caller).await?;
        let grant = &call.caller.grant;
        let caller = AgentCaller {
            thread_id: grant.thread_id.clone(),
            instance_id: grant.instance_id.clone(),
            request_namespace: grant.credential_id.clone(),
            may_orchestrate: call.caller.may(McpCapability::Orchestration),
            environment_id: self.services.environment_id().await?.to_owned(),
        };
        let (name, result) = match self.task {
            Task::Delegate => (
                "delegate_task",
                tasks.delegate(&caller, call.arguments).await,
            ),
            Task::Status => {
                let task = id_argument(&call.arguments, "taskId").unwrap_or_default();
                let task = NodeId::try_from(task.to_owned()).map_err(unavailable)?;
                ("task_status", tasks.status(&caller, &task).await)
            }
            Task::Cancel => ("task_cancel", tasks.cancel(&caller, call.arguments).await),
        };
        Ok(output(name, &result.map_err(refused)?))
    }
}
