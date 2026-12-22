//! `orchestrator_capabilities`. What it lists is `talia-cmd-delegation`'s to
//! know; this finds the caller and refuses who may not ask.

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::Want;
use talia_kernel::DelegatedTasks;
use talia_provider::McpCapability;

use super::access::{Services, unavailable};
use super::output;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

pub(super) struct Capabilities {
    pub services: Arc<Services>,
    pub delegated: Want<dyn DelegatedTasks>,
}

#[async_trait]
impl Tool for Capabilities {
    fn is_available(&self) -> bool {
        self.delegated.get().is_some() && self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        if !call.caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This MCP credential does not grant orchestration capabilities.",
            ));
        }
        let (calling, thread) = match call.caller.outside() {
            None => {
                let (calling, thread) = services.thread(&call.caller, None).await?;
                (calling, Some(thread))
            }
            Some(_) => (services.caller(&call.caller).await?, None),
        };
        let delegated = self.delegated.get();
        let delegated = delegated.ok_or_else(|| unavailable("no delegated tasks"))?;
        let found = delegated
            .capabilities(
                thread.as_ref(),
                calling.runtime_mode,
                calling.interaction_mode,
                call.arguments,
            )
            .await
            .map_err(|refusal| ToolError::orchestrator(refusal.code, refusal.message))?;
        Ok(output("orchestrator_capabilities", &found))
    }
}
