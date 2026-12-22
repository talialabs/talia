//! `t3_thread_configure` (`mcp/toolkits/thread/handlers.ts`): what a thread
//! runs with, and changing its model.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_contracts::ProviderOptionDescriptor as Descriptor;
use talia_kernel::{ProviderSnapshot, ProviderSnapshots};
use talia_model::{ModelSelection, RuntimeMode};

use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::id_argument;

/// `ACP_SESSION_MODE_OPTION_ID`
const SESSION_MODE: &str = "_t3/session-mode";

pub(super) struct Configure {
    pub services: Arc<Services>,
    pub providers: Want<dyn ProviderSnapshots>,
}

#[async_trait]
impl Tool for Configure {
    fn is_available(&self) -> bool {
        let services = &self.services;
        services.reads.get().is_some() && services.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.configure(&call.caller, &call.arguments).await
    }
}

/// The options that set an agent's own mode.
fn sets_mode(descriptor: &Descriptor, id: &str) -> bool {
    match descriptor {
        Descriptor::SelectProviderOptionDescriptor(option) => {
            option.id.as_str() == id && json!(option.role) == json!("mode")
        }
        Descriptor::BooleanProviderOptionDescriptor(option) => {
            option.id.as_str() == id && !json!(option.role).is_null()
        }
    }
}

/// What each provider instance last said of itself.
pub(in crate::tools) fn current(providers: &Want<dyn ProviderSnapshots>) -> Vec<ProviderSnapshot> {
    let providers = providers.get();
    providers
        .map(|providers| providers.current())
        .unwrap_or_default()
}

/// `refuseAgentModePick`: an agent's own mode can skip the approvals its
/// runtime mode asks for, so only a full-access caller may pick one. `held` is
/// what the thread already has, `cwd` the folder whose own models count.
pub(in crate::tools) fn refuse_agent_mode(
    providers: &[ProviderSnapshot],
    cwd: Option<&str>,
    caller: RuntimeMode,
    held: Option<&ModelSelection>,
    selection: &ModelSelection,
) -> Result<(), ToolError> {
    if caller == RuntimeMode::FullAccess {
        return Ok(());
    }
    let descriptors: Vec<&Descriptor> = providers
        .iter()
        .filter(|provider| provider.instance_id == selection.instance_id)
        // `withWorkspaceModels`: a folder's own config can add models.
        .flat_map(|provider| {
            let mut folders = provider.workspace_snapshots.iter().flatten();
            let folder = folders.find(|folder| Some(folder.cwd.as_str()) == cwd);
            let models = folder.and_then(|folder| folder.models.as_ref()?.as_ref());
            models.unwrap_or(&provider.models)
        })
        .filter_map(|model| model.capabilities.as_ref())
        .filter_map(|capabilities| capabilities.option_descriptors.as_ref()?.as_ref())
        .flatten()
        .collect();
    let held = held.and_then(|held| {
        held.options
            .as_ref()
            .filter(|_| held.instance_id == selection.instance_id)
    });
    let picked = selection.options.iter().flat_map(|options| &options.0);
    for pick in picked {
        let id = pick.id.as_str();
        let mode = id == SESSION_MODE || descriptors.iter().any(|it| sets_mode(it, id));
        if mode && !held.is_some_and(|held| held.0.contains(pick)) {
            return Err(ToolError::orchestrator(
                "runtime_mode_escalation_denied",
                format!(
                    "Option {id} sets the agent's own mode, which T3 cannot hold to {}. Only a full-access caller may set it; leave it out.",
                    caller.as_str()
                ),
            ));
        }
    }
    Ok(())
}

impl Configure {
    async fn configure(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let named = id_argument(arguments, "threadId");
        let Some(asked) = arguments.get("modelSelection") else {
            let (_, thread) = services.thread(caller, named).await?;
            let found = json!({
                "threadId": thread.id,
                "modelSelection": thread.model_selection,
                "runtimeMode": thread.runtime_mode,
                "interactionMode": thread.interaction_mode,
            });
            return Ok(output("t3_thread_configure", &found));
        };
        let selection: ModelSelection = serde_json::from_value(asked.clone()).map_err(|error| {
            let why = format!("Invalid modelSelection: {error}");
            ToolError::orchestrator("invalid_request", why)
        })?;
        let calling = services.writing_caller(caller, named).await?;
        let (_, thread) = services.thread(caller, named).await?;
        let held = Some(&thread.model_selection);
        let providers = current(&self.providers);
        refuse_agent_mode(&providers, None, calling.runtime_mode, held, &selection)?;
        let current = json!(thread.provider_instance_id);
        if current != json!(selection.instance_id) {
            return Err(ToolError::orchestrator(
                "invalid_request",
                "Switching a thread's provider is not built on this server yet. Nothing was changed. To use another provider, start a new thread on it with t3_thread_launch."
                    .to_owned(),
            ));
        }
        let command = json!({
            "type": "thread.model-selection.set",
            "commandId": services.new_command_id(),
            "threadId": thread.id,
            "modelSelection": selection,
        });
        let dispatched = services.dispatch(&calling, command).await?;
        Ok(output(
            "t3_thread_configure",
            &json!({ "sequence": dispatched.sequence }),
        ))
    }
}
