//! Which agent, model and options a child runs with (`resolveTarget`).

use std::collections::HashSet;

use talia_contracts::{
    ProviderOptionDescriptor as Descriptor, ProviderOptionSelection as Selection,
    ProviderOptionSelections, TrimmedNonEmptyString,
};
use talia_kernel::AgentToolFailure;
use talia_kernel::ProviderSnapshot as Provider;
use talia_model::*;
use talia_rules as rules;

use super::arguments::Target;
use super::folder::with_folder_models;

use super::{missing, modes, provider, refusal};
use crate::Delegation;

pub(super) struct Resolved {
    pub selection: ModelSelection,
    /// Empty when the provider did not say.
    pub runtime_modes: Vec<RuntimeMode>,
}

/// What a target is resolved with.
struct Asked<'a> {
    parent: &'a Thread,
    target: &'a Target,
    options: Option<Vec<Selection>>,
    /// Upstream has run this command already, and only gives its answer again.
    is_retry: bool,
    capable: HashSet<ProviderInstanceId>,
    settings: Option<&'a ServerSettings>,
}

fn unavailable(why: String) -> AgentToolFailure {
    refusal("provider_unavailable", why)
}

fn known(options: Vec<Selection>, descriptors: Option<&[Descriptor]>) -> Vec<Selection> {
    let Some(descriptors) = descriptors else {
        return options;
    };
    let is_known =
        |option: &Selection| { descriptors.iter() }.any(|d| *provider::id(d) == option.id);
    options.into_iter().filter(is_known).collect()
}

/// Puts `option` in the place of the one with its id, or last.
fn set(options: &mut Vec<Selection>, option: Selection) {
    match options.iter_mut().find(|other| other.id == option.id) {
        Some(other) => *other = option,
        None => options.push(option),
    }
}

impl Asked<'_> {
    fn is_enabled(&self, instance: &ProviderInstanceId) -> bool {
        self.settings.is_none_or(|settings| {
            let project = Some(self.parent.project_id.as_str());
            rules::resolve_project_provider_instance_enabled(settings, project, instance.as_str())
        })
    }

    /// The instance asked for, the first that works for the driver asked for, or
    /// the parent's.
    fn instance(&self, providers: &[Provider]) -> Result<ProviderInstanceId, AgentToolFailure> {
        let inherited = &self.parent.model_selection.instance_id;
        if let Some(instance) = &self.target.provider_instance_id {
            return Ok(instance.clone());
        }
        let Some(driver) = &self.target.driver_kind else {
            return Ok(inherited.clone());
        };
        let candidates: Vec<&Provider> = { providers.iter() }
            .filter(|p| p.driver == *driver && self.capable.contains(&p.instance_id))
            .collect();
        if candidates.is_empty() {
            return Err(unavailable(format!(
                "No V2 provider adapter is registered for driver {driver}."
            )));
        }
        let mut healthy: Vec<&Provider> = { candidates.into_iter() }
            .filter(|provider| provider::constraints(provider, true).is_empty())
            .collect();
        // The parent's own comes first.
        healthy.sort_by_key(|provider| provider.instance_id != *inherited);
        let enabled = { healthy.iter() }
            .find(|provider| self.is_retry || self.is_enabled(&provider.instance_id));
        enabled
            .map(|provider| provider.instance_id.clone())
            .ok_or_else(|| {
                unavailable(match healthy.is_empty() {
                    true => format!("No available V2 provider instance for driver {driver}."),
                    false => {
                        format!("No instance of driver {driver} is enabled for this project.")
                    }
                })
            })
    }

    fn resolve(&self, providers: &[Provider]) -> Result<Resolved, AgentToolFailure> {
        let instance = self.instance(providers)?;
        let Some(found) = providers.iter().find(|p| p.instance_id == instance) else {
            let why = format!("Provider instance {instance} is not registered.");
            return Err(unavailable(why));
        };
        if let Some(driver) = &self.target.driver_kind
            && found.driver != *driver
        {
            let why = format!(
                "Provider instance {instance} uses driver {}, not {driver}.",
                found.driver
            );
            return Err(refusal("invalid_request", why));
        }
        let constraints = provider::constraints(found, self.capable.contains(&instance));
        if !constraints.is_empty() {
            let why = constraints.join(" ");
            return Err(unavailable(format!(
                "Provider {instance} cannot run a child task: {why}"
            )));
        }

        let inherited = &self.parent.model_selection;
        let is_inherited = instance == inherited.instance_id;
        let requested = self.target.model.as_ref();
        let suffixed = requested.and_then(|model| provider::with_thinking_suffix(found, model));
        let model: Option<TrimmedNonEmptyString> = match (&suffixed, requested) {
            (Some((family, _)), _) => Some(family.slug.clone()),
            (None, Some(model)) => Some(model.clone()),
            (None, None) if is_inherited => Some(inherited.model.clone()),
            // A retry resolves as it did before anyone had preferences.
            (None, None) if self.is_retry => found.models.first().map(|model| model.slug.clone()),
            (None, None) => {
                provider::default_model(found, self.settings).map(|model| model.slug.clone())
            }
        };
        let Some(model) = model else {
            let why = format!("Provider {instance} has no model available for inheritance.");
            return Err(refusal("model_unavailable", why));
        };
        let switched = match requested {
            None => None,
            Some(_) => {
                let switched = provider::switched_catalog(found, &model, self.options.as_deref());
                if switched.is_none() {
                    provider::require_advertised(found, &model)?;
                }
                switched
            }
        };
        let advertised = provider::advertised(found, &model);
        let descriptors = advertised.or(switched).and_then(provider::options);
        let picked = match self.options.clone() {
            None => None,
            Some(options) => {
                // As upstream does it: options are read against the catalog they
                // switch to, or else against the model's own.
                let described = switched.or(advertised).and_then(provider::options);
                match provider::validate(found, &model, options, described) {
                    Ok(options) => Some(options),
                    // What a retry asked for was taken when it was first sent.
                    Err(_) if self.is_retry => None,
                    Err(refusal) => return Err(refusal),
                }
            }
        };
        let held = inherited.options.as_deref().map(Vec::as_slice);
        if !self.is_retry {
            modes::refuse_agent_mode(
                self.parent.runtime_mode,
                picked.as_deref().unwrap_or_default(),
                descriptors.unwrap_or_default(),
                held.filter(|_| is_inherited).unwrap_or_default(),
            )?;
        }

        let slug = |name: &TrimmedNonEmptyString| {
            let listed = provider::advertised(found, name);
            listed.map_or_else(|| name.clone(), |listed| listed.slug.clone())
        };
        let mut options = match held {
            Some(held) if is_inherited && slug(&model) == slug(&inherited.model) => {
                let held = provider::with_legacy_ultracode(descriptors, held.to_vec());
                Some(known(held, descriptors))
            }
            _ => None,
        };
        let thinking = suffixed.map(|(_, thinking)| thinking);
        if picked.is_some() || thinking.is_some() {
            // An empty list clears what the parent has.
            let cleared = picked.as_ref().is_some_and(Vec::is_empty);
            let mut merged = options.filter(|_| !cleared).unwrap_or_default();
            if let Some(thinking) = thinking.filter(|_| !cleared) {
                set(&mut merged, thinking);
            }
            for option in picked.into_iter().flatten() {
                set(&mut merged, option);
            }
            options = Some(merged);
        }
        Ok(Resolved {
            selection: ModelSelection {
                instance_id: instance,
                model,
                options: options.map(ProviderOptionSelections),
            },
            runtime_modes: modes::supported(found).to_vec(),
        })
    }
}

impl Delegation {
    /// Checks an instance again before refusing it: health is only looked at
    /// while a client watches (`resolveTargetRechecking`).
    pub(super) async fn resolve_target(
        &self,
        parent: &Thread,
        target: Option<Target>,
        is_retry: bool,
    ) -> Result<Resolved, AgentToolFailure> {
        let services = self.services();
        let adapters = services.adapters.get().ok_or_else(missing)?;
        let providers = services.providers.get().ok_or_else(missing)?;
        let settings = services.settings.get().map(|settings| settings.current());
        let target = target.unwrap_or_default();
        let asked = Asked {
            parent,
            options: target.options()?,
            target: &target,
            is_retry,
            capable: adapters.list().await.into_iter().collect(),
            settings: settings.as_deref(),
        };
        let folder = self.folder_of(parent).await;
        let folder = folder.as_deref();
        let first = asked.resolve(&with_folder_models(providers.current(), folder));
        let instance = match (&target.provider_instance_id, &target.driver_kind) {
            (Some(instance), _) => instance,
            (None, None) => &parent.model_selection.instance_id,
            (None, Some(_)) => return first,
        };
        match first {
            Err(refusal)
                if matches!(refusal.code, "provider_unavailable" | "model_unavailable") =>
            {
                let mut found = providers.refresh(instance).await;
                if let Some(folder) = folder {
                    found = providers.refresh_folder(instance, folder).await;
                }
                asked.resolve(&with_folder_models(found, folder))
            }
            first => first,
        }
    }

    /// Refuses an instance the project has switched off
    /// (`assertProviderInstanceEnabled`).
    pub(super) fn require_enabled(
        &self,
        project: &ProjectId,
        instance: &ProviderInstanceId,
    ) -> Result<(), AgentToolFailure> {
        let settings = self.services().settings.get();
        let Some(settings) = settings.map(|settings| settings.current()) else {
            return Ok(());
        };
        let (of, id) = (Some(project.as_str()), instance.as_str());
        if rules::resolve_project_provider_instance_enabled(&settings, of, id) {
            return Ok(());
        }
        let why = format!("Provider instance \"{instance}\" is disabled for project {project}.");
        Err(refusal("invalid_request", why))
    }
}
