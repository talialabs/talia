//! The selection a new top-level thread takes of one its caller names
//! (`validateLaunchModelSelection`, `mcp/toolkits/project/handlers.ts`).

use talia_contracts::{ProviderOptionDescriptor as Descriptor, ProviderOptionSelections};
use talia_kernel::AgentToolFailure;
use talia_kernel::ProviderSnapshot as Provider;
use talia_model::*;

use super::folder::with_folder_models;
use super::{missing, modes, provider};
use crate::Delegation;

fn checked(
    providers: &[Provider],
    caller: Option<&Thread>,
    caller_runtime_mode: RuntimeMode,
    requested: &ModelSelection,
) -> Result<ModelSelection, AgentToolFailure> {
    let instance = &requested.instance_id;
    let found = providers.iter().find(|p| p.instance_id == *instance);
    let picked = requested
        .options
        .as_ref()
        .map(|options| options.0.as_slice());
    // Repeating what the caller already runs with grants nothing new.
    let inherited = caller.map(|caller| &caller.model_selection);
    let held = inherited
        .filter(|inherited| inherited.instance_id == *instance)
        .and_then(|inherited| inherited.options.as_ref())
        .map(|options| options.0.as_slice());
    let descriptors: Vec<Descriptor> = found
        .iter()
        .flat_map(|found| &found.models)
        .filter_map(provider::options)
        .flatten()
        .cloned()
        .collect();
    modes::refuse_agent_mode(
        caller_runtime_mode,
        picked.unwrap_or_default(),
        &descriptors,
        held.unwrap_or_default(),
    )?;
    let Some(found) = found else {
        return Ok(requested.clone());
    };
    let model = requested.model.as_str();
    let switched = provider::switched_catalog(found, model, picked);
    if switched.is_none() {
        provider::require_advertised(found, model)?;
    }
    let Some(picked) = picked else {
        return Ok(requested.clone());
    };
    let described = switched
        .or_else(|| provider::advertised(found, model))
        .and_then(provider::options);
    let options = provider::validate(found, model, picked.to_vec(), described)?;
    Ok(ModelSelection {
        options: Some(ProviderOptionSelections(options)),
        ..requested.clone()
    })
}

impl Delegation {
    /// Looks at the folder again before refusing a model it may have gained.
    pub(super) async fn selection_for_launch(
        &self,
        caller: Option<&Thread>,
        caller_runtime_mode: RuntimeMode,
        requested: ModelSelection,
        folder: Option<&str>,
    ) -> Result<ModelSelection, AgentToolFailure> {
        let providers = self.services().providers.get().ok_or_else(missing)?;
        let check = |found| {
            let found = with_folder_models(found, folder);
            checked(&found, caller, caller_runtime_mode, &requested)
        };
        match (check(providers.current()), folder) {
            (Err(refusal), Some(folder)) if refusal.code == "model_unavailable" => {
                let instance = &requested.instance_id;
                check(providers.refresh_folder(instance, folder).await)
            }
            (checked, _) => checked,
        }
    }
}
