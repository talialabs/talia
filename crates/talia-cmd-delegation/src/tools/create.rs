//! What a thread of `create_threads` runs with (`createThreads`,
//! `mcp/OrchestratorMcpService.ts:3810-3848`).

use serde_json::Value;
use talia_kernel::{AgentToolFailure, CreatedThread, CreatedThreadTarget};

use super::arguments::Target;
use super::modes;
use crate::Delegation;

impl Delegation {
    pub(super) async fn created_thread_target(
        &self,
        request: CreatedThread<'_>,
    ) -> Result<CreatedThreadTarget, AgentToolFailure> {
        let receipt = self.services().sink.get().receipt(request.command_id).await;
        let is_retry = receipt.is_ok_and(|receipt| receipt.is_some());
        let mut target = match request.target {
            None | Some(Value::Null) => None,
            Some(target) => Some(Target::read(target)?),
        };
        // A retry resolves for the agent its thread was made with.
        if is_retry && let Some(made) = self.shell(request.thread_id).await? {
            let target = target.get_or_insert_with(Target::default);
            target.provider_instance_id = Some(made.model_selection.instance_id);
        }
        let parent = request.parent;
        let resolved = self.resolve_target(parent, target, is_retry).await?;
        let instance = &resolved.selection.instance_id;
        let runtime_mode = modes::runtime_mode(
            parent.runtime_mode,
            request.runtime_mode,
            instance,
            &resolved.runtime_modes,
        )?;
        let interaction_mode =
            modes::interaction_mode(parent.interaction_mode, request.interaction_mode)?;
        if !is_retry {
            self.require_enabled(&parent.project_id, instance)?;
        }
        Ok(CreatedThreadTarget {
            selection: resolved.selection,
            runtime_mode,
            interaction_mode,
            is_retry,
        })
    }
}
