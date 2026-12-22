//! Who may do what to which thread (`threadAccess.ts`, `McpToolAccess.ts`).

use std::sync::Arc;

use serde_json::{Map, Value};
use talia_app::{Need, ServerOptions};
use talia_kernel::Env;
use talia_prims::js;
use talia_shell::ShellReader;
use talia_store::Store;
use tokio::sync::OnceCell;

use crate::caller::Caller;
use crate::tool::ToolError;
use talia_provider::McpCapability;

/// What the tools use of the server.
pub(crate) struct Services {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub options: Need<ServerOptions>,
    pub environment_id: OnceCell<String>,
}

/// The calling thread as it is now.
pub(crate) struct Calling {
    pub shell: Value,
}

pub(crate) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `unavailable`: the agent is not told what broke, the log is.
pub(crate) fn unavailable(error: impl std::fmt::Display) -> ToolError {
    tracing::warn!(%error, "an MCP tool failed");
    ToolError::orchestrator(
        "orchestration_error",
        "The operation could not be completed.",
    )
}

/// `isLiveCallerShell`: its turn runs, or a subagent of it still works in the
/// background.
fn is_live(shell: &Value, instance: &str) -> bool {
    let background = shell
        .get("pendingBackgroundTasks")
        .and_then(Value::as_array)
        .is_some_and(|tasks| {
            tasks.iter().any(|task| {
                text(task, "kind") == Some("subagent")
                    && text(task, "providerInstanceId") == Some(instance)
            })
        });
    text(shell, "archivedAt").is_none()
        && text(shell, "providerInstanceId") == Some(instance)
        && (text(shell, "activeRunId").is_some() || background)
}

impl Services {
    pub fn shells(&self) -> ShellReader {
        ShellReader::new(
            self.store.get().as_ref().clone(),
            None,
            self.env.get().clock.clone(),
        )
    }

    pub async fn environment_id(&self) -> Result<&str, ToolError> {
        let read = self.environment_id.get_or_try_init(|| async {
            let folder = self.options.get().state_dir.clone();
            let uuids = Arc::clone(&self.env.get().uuids);
            let read = move || talia_auth::environment_id(&folder, uuids.as_ref());
            tokio::task::spawn_blocking(read)
                .await
                .map_err(unavailable)?
                .map_err(unavailable)
        });
        Ok(read.await?.as_str())
    }

    /// The thread as the sidebar shows it. `None` once it is deleted.
    pub async fn shell(&self, thread_id: &str) -> Result<Option<Value>, talia_shell::ReadError> {
        let shell = self.shells().thread_shell(thread_id).await?;
        Ok(shell.map(talia_shell::Shell::into_value))
    }

    /// `loadCaller`.
    pub async fn load_caller(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        let id = caller.grant.thread_id.as_str();
        let shell = self.shell(id).await.map_err(unavailable)?;
        let Some(shell) = shell else {
            return Err(ToolError::orchestrator(
                "thread_not_found",
                "The calling thread was not found.",
            ));
        };
        Ok(Calling { shell })
    }

    /// `readCaller`: what a tool that only looks asks of the caller.
    pub async fn read_caller(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        if !caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This credential cannot control threads.",
            ));
        }
        self.load_caller(caller).await
    }

    /// `actsAsCaller`: only an agent that works may act.
    pub async fn acting_caller(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        let calling = self.load_caller(caller).await?;
        if is_live(&calling.shell, caller.grant.instance_id.as_str()) {
            return Ok(calling);
        }
        Err(ToolError::orchestrator(
            "parent_not_active",
            "The calling provider no longer owns an active thread run.",
        ))
    }
}

/// An id as upstream decodes it: without the space around it.
pub(crate) fn id_argument<'a>(arguments: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str).map(js::trim)
}
