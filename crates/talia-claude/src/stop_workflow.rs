//! `orchestration.stopWorkflow` (`ThreadManagementService.ts`,
//! `stopWorkflow`): a person stops a workflow Claude runs in its own session.
//! The records say which session has it, and its CLI is told; the CLI's own
//! report then ends the workflow and its agents.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, Want};
use talia_kernel::{
    ClaudeWorkflows, Dispatcher, Reads, RecordFilter, Sessions, WorkflowStopRefusal,
};
use talia_model::{NodeId, RecordField, ThreadId};

use crate::adapter::DRIVER;

/// So that an agent that never answers cannot hold the thread's lock.
const ANSWER_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub(crate) struct StopWorkflow {
    pub reads: Need<dyn Reads>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub sessions: Want<dyn Sessions>,
}

enum Refused {
    NotRunning,
    Unsupported,
    /// With what stood in the way, where something said.
    Unavailable(Option<String>),
    StopFailed(String),
}

impl Refused {
    fn wire(&self, thread_id: &ThreadId, subagent_id: &NodeId) -> Value {
        let (reason, cause) = match self {
            Self::NotRunning => ("not-running", None),
            Self::Unsupported => ("unsupported", None),
            Self::Unavailable(cause) => ("unavailable", cause.as_ref()),
            Self::StopFailed(cause) => ("stop-failed", Some(cause)),
        };
        let mut error = json!({
            "_tag": "OrchestrationV2StopWorkflowError",
            "threadId": thread_id,
            "subagentId": subagent_id,
            "reason": reason,
        });
        if let Some(cause) = cause {
            error["cause"] = json!({"name": "Error", "message": cause});
        }
        error
    }
}

/// For the agents' tool, which stops as the app's button does.
#[async_trait]
impl ClaudeWorkflows for StopWorkflow {
    async fn stop(&self, thread: &ThreadId, subagent: &NodeId) -> Result<(), WorkflowStopRefusal> {
        let (service, thread, subagent) = (self.clone(), thread.clone(), subagent.clone());
        // A call that is given up on must not leave the Stop half told.
        let stopped = tokio::spawn(async move { service.stop(&thread, &subagent).await }).await;
        match stopped {
            Ok(Ok(())) => Ok(()),
            Ok(Err(refused)) => Err(match refused {
                Refused::NotRunning => WorkflowStopRefusal::NotRunning,
                Refused::Unsupported => WorkflowStopRefusal::Unsupported,
                Refused::Unavailable(_) => WorkflowStopRefusal::Unavailable,
                Refused::StopFailed(_) => WorkflowStopRefusal::StopFailed,
            }),
            Err(_) => Err(WorkflowStopRefusal::StopFailed),
        }
    }
}

impl StopWorkflow {
    pub async fn answer(self, request: RpcRequest) -> Result<Value, RpcError> {
        let part = |key: &str| {
            let text = request.payload.get(key).and_then(Value::as_str);
            text.ok_or_else(|| RpcError::Die(format!("{key} is missing")))
        };
        let die = |error: &dyn std::fmt::Display| RpcError::Die(error.to_string());
        let thread_id = ThreadId::new(part("threadId")?).map_err(|error| die(&error))?;
        let subagent_id = NodeId::new(part("subagentId")?).map_err(|error| die(&error))?;
        // A client that leaves must not leave the Stop half told.
        let (thread, subagent) = (thread_id.clone(), subagent_id.clone());
        let stopped = tokio::spawn(async move { self.stop(&thread, &subagent).await }).await;
        match stopped.map_err(|error| die(&error))? {
            Ok(()) => Ok(Value::Null),
            Err(refused) => Err(RpcError::Fail(refused.wire(&thread_id, &subagent_id))),
        }
    }

    async fn stop(&self, thread_id: &ThreadId, subagent_id: &NodeId) -> Result<(), Refused> {
        let unreadable =
            |error: &dyn std::fmt::Display| Refused::Unavailable(Some(error.to_string()));
        let _lock = self.dispatcher.get().lock_thread(thread_id).await;
        let fields = [
            RecordField::Subagents,
            RecordField::Runs,
            RecordField::ProviderThreads,
        ];
        let records = self
            .reads
            .get()
            .thread_records(thread_id, &fields, RecordFilter::default())
            .await
            .map_err(|error| unreadable(&error))?;
        if records.thread.deleted_at.is_some() {
            return Err(Refused::Unavailable(None));
        }
        let task = records
            .subagents
            .iter()
            .find(|task| task.id == *subagent_id)
            .filter(|task| {
                task.thread_id == *thread_id
                    && matches!(task.workflow, Some(Some(_)))
                    && task.status == talia_contracts::OrchestrationV2SubagentStatus::Running
            })
            .ok_or(Refused::NotRunning)?;
        if task.origin != talia_contracts::OrchestrationV2SubagentOrigin::ProviderNative
            || task.driver.as_str() != DRIVER
        {
            return Err(Refused::Unsupported);
        }
        let run = records
            .runs
            .iter()
            .find(|run| task.run_id.as_ref() == Some(&run.id));
        let provider_thread_id = task
            .provider_thread_id
            .clone()
            .or_else(|| run.and_then(|run| run.provider_thread_id.clone()));
        let provider_thread = records.provider_threads.iter().find(|candidate| {
            provider_thread_id.as_ref() == Some(&candidate.id)
                && candidate.app_thread_id.as_ref() == Some(thread_id)
                && candidate.provider_instance_id == task.provider_instance_id
                && candidate.driver == task.driver
        });
        let native = task
            .native_task_ref
            .as_ref()
            .and_then(|native| native.native_id.as_ref())
            .map(ToString::to_string);
        let session_id = provider_thread.and_then(|thread| thread.provider_session_id.clone());
        let (Some(provider_thread), Some(session_id), Some(native)) =
            (provider_thread, session_id, native)
        else {
            return Err(Refused::Unavailable(None));
        };
        let sessions = self.sessions.get().ok_or(Refused::Unavailable(None))?;
        let session = sessions
            .get(&session_id)
            .await
            .ok_or(Refused::Unavailable(None))?;
        if !session.features().stop_task {
            return Err(Refused::Unsupported);
        }
        let stopping = session.stop_task(provider_thread, native);
        match tokio::time::timeout(ANSWER_WAIT, stopping).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(Refused::StopFailed(error.to_string())),
            Err(error) => Err(Refused::StopFailed(error.to_string())),
        }
    }
}
