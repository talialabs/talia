//! What a provider offers and what keeps it from working
//! (`mcp/OrchestratorMcpService.ts:360-645`).

use std::collections::HashMap;

use talia_contracts::{
    ProviderOptionDescriptor as Descriptor, ProviderOptionSelection as Selection,
    ProviderOptionSelectionValue as Choice, SelectProviderOptionDescriptor as Select,
    SelectProviderOptionDescriptorRole as Role, ServerProviderAuthStatus as AuthStatus,
    ServerProviderAvailability as Availability, ServerProviderModel as Model,
    ServerProviderState as State, TrimmedNonEmptyString,
};
use talia_kernel::AgentToolFailure;
use talia_kernel::ProviderSnapshot as Provider;
use talia_model::*;
use talia_prims::js;

use super::refusal;
use crate::support::value;

/// How many models an answer names.
const LISTED: usize = 8;

pub(super) fn id(option: &Descriptor) -> &TrimmedNonEmptyString {
    match option {
        Descriptor::SelectProviderOptionDescriptor(option) => &option.id,
        Descriptor::BooleanProviderOptionDescriptor(option) => &option.id,
    }
}

pub(super) fn sets_mode(option: &Descriptor) -> bool {
    match option {
        Descriptor::SelectProviderOptionDescriptor(option) => {
            value(&option.role) == Some(&Role::Mode)
        }
        Descriptor::BooleanProviderOptionDescriptor(option) => value(&option.role).is_some(),
    }
}

fn select(option: &Descriptor) -> Option<&Select> {
    match option {
        Descriptor::SelectProviderOptionDescriptor(option) => Some(option),
        Descriptor::BooleanProviderOptionDescriptor(_) => None,
    }
}

fn offers(option: &Select, picked: &Choice) -> bool {
    let picked = match picked {
        Choice::TrimmedNonEmptyString(picked) => picked,
        Choice::Bool(_) => return false,
    };
    option.options.iter().any(|choice| choice.id == *picked)
}

/// `None` when the provider did not say which options the model has.
pub(super) fn options(model: &Model) -> Option<&[Descriptor]> {
    let capabilities = model.capabilities.as_ref()?;
    value(&capabilities.option_descriptors).map(Vec::as_slice)
}

/// The model of this slug, or else of this alias.
pub(super) fn advertised<'a>(provider: &'a Provider, model: &str) -> Option<&'a Model> {
    let named = provider.models.iter().find(|listed| *listed.slug == *model);
    named.or_else(|| {
        let wanted = js::to_lower_case(model);
        provider.models.iter().find(|listed| {
            let mut aliases = value(&listed.aliases).into_iter().flatten();
            aliases.any(|alias| js::to_lower_case(alias) == wanted)
        })
    })
}

/// Why a child cannot run on this provider (`providerConstraints`).
pub(super) fn constraints(provider: &Provider, has_adapter: bool) -> Vec<String> {
    let mut found = Vec::new();
    if !has_adapter {
        found.push("No V2 provider adapter is registered.".to_owned());
    }
    if value(&provider.availability) == Some(&Availability::Unavailable) {
        let reason = value(&provider.unavailable_reason).map(ToString::to_string);
        found.push(reason.unwrap_or_else(|| "Provider driver is unavailable.".to_owned()));
    }
    if !provider.enabled {
        // What else it says of itself was never looked up.
        found.push("Provider instance is disabled.".to_owned());
        return found;
    }
    if !provider.installed {
        found.push("Provider executable is not installed.".to_owned());
    }
    if matches!(provider.status, State::Error | State::Disabled) {
        let message = value(&provider.message).map(ToString::to_string);
        let status = provider.status.as_str();
        found.push(message.unwrap_or_else(|| format!("Provider status is {status}.")));
    }
    if provider.auth.status == AuthStatus::Unauthenticated {
        found.push("Provider is not authenticated.".to_owned());
    }
    found
}

/// Antigravity's ids may end with the thinking level: the family's model, and
/// the option that sets the level (`antigravitySuffixedModel`).
pub(super) fn with_thinking_suffix<'a>(
    provider: &'a Provider,
    model: &str,
) -> Option<(&'a Model, Selection)> {
    if *provider.driver != *"antigravity" || advertised(provider, model).is_some() {
        return None;
    }
    let (family, level) = model.rsplit_once('-')?;
    let family = provider.models.iter().find(|m| *m.slug == *family)?;
    let mut selects = options(family)?.iter().filter_map(select);
    let thinking = selects.find(|option| value(&option.role) == Some(&Role::Reasoning))?;
    let level = Choice::TrimmedNonEmptyString(TrimmedNonEmptyString::new(level).ok()?);
    offers(thinking, &level).then(|| {
        let id = thinking.id.clone();
        (family, Selection { id, value: level })
    })
}

/// On the generic ACP driver an unlisted model can belong to the catalog that
/// another picked option switches to. Returns the listed model with that switch
/// (`modelCatalogSwitchedByOptions`).
pub(super) fn switched_catalog<'a>(
    provider: &'a Provider,
    model: &str,
    picked: Option<&[Selection]>,
) -> Option<&'a Model> {
    let picked = picked?;
    if *provider.driver != *"acpRegistry" || advertised(provider, model).is_some() {
        return None;
    }
    let switches = |model: &&Model| {
        picked.iter().any(|picked| {
            let mut known = options(model).unwrap_or_default().iter();
            let option = known.find(|option| *id(option) == picked.id);
            option.and_then(select).is_some_and(|option| {
                let current = value(&option.current_value).cloned();
                value(&option.role).is_none()
                    && current.map(Choice::TrimmedNonEmptyString).as_ref() != Some(&picked.value)
                    && offers(option, &picked.value)
            })
        })
    };
    provider.models.iter().find(switches)
}

/// Models to try instead: with the same name behind the last `/`, or a few.
fn hint(models: &[Model], requested: &str) -> String {
    let last = |slug: &str| js::to_lower_case(slug.rsplit('/').next().unwrap_or(slug));
    let slugs = |models: &[&Model]| {
        let listed = models.iter().take(LISTED);
        let slugs: Vec<&str> = listed.map(|model| model.slug.as_str()).collect();
        slugs.join(", ")
    };
    let wanted = last(requested);
    let close: Vec<&Model> = { models.iter() }
        .filter(|model| last(&model.slug) == wanted)
        .collect();
    if !close.is_empty() {
        return format!("Did you mean {}?", slugs(&close));
    }
    let mut listed: Vec<&Model> = models.iter().collect();
    listed.sort_by_key(|model| value(&model.is_legacy) == Some(&true));
    let more = match models.len().saturating_sub(LISTED) {
        0 => String::new(),
        more => format!(" and {more} more; orchestrator_capabilities with search finds them"),
    };
    format!("Advertised models: {}{more}.", slugs(&listed))
}

/// A provider that lists no models takes any (`requireAdvertisedModel`).
pub(super) fn require_advertised(provider: &Provider, model: &str) -> Result<(), AgentToolFailure> {
    if provider.models.is_empty() || advertised(provider, model).is_some() {
        return Ok(());
    }
    let instance = &provider.instance_id;
    let mut newer = provider.update_required_models.iter().flatten();
    let why = match newer.find(|listed| *listed.slug == *model) {
        None => format!(
            "Model {model} is not advertised by provider {instance}. {}",
            hint(&provider.models, model)
        ),
        Some(listed) => {
            let with_v = |version: &str| match version.starts_with('v') {
                true => version.to_owned(),
                false => format!("v{version}"),
            };
            let detected = value(&provider.installed_version).or(provider.version.as_ref());
            let detected = detected.map(|version| with_v(version));
            format!(
                "Model {model} needs provider {instance} at {} or newer, but the detected CLI is {}. Ask the user to update it or point the provider's binary path at a newer install.",
                with_v(&listed.min_version),
                detected.unwrap_or_else(|| "an unknown version".to_owned())
            )
        }
    };
    Err(refusal("model_unavailable", why))
}

/// `ultracode` used to be an effort and is a switch now
/// (`withLegacyUltracodeEffort`).
pub(super) fn with_legacy_ultracode(
    descriptors: Option<&[Descriptor]>,
    picked: Vec<Selection>,
) -> Vec<Selection> {
    let text = |text: &str| TrimmedNonEmptyString::new(text).ok();
    let is = |choice: &Choice, wanted: &str| matches!(choice, Choice::TrimmedNonEmptyString(choice) if **choice == *wanted);
    let first = |id: &str| picked.iter().find(|picked| *picked.id == *id);
    let has_switch = { descriptors.unwrap_or_default().iter() }
        .any(|option| select(option).is_none() && **id(option) == *"ultracode");
    let asked = first("effort").is_some_and(|picked| is(&picked.value, "ultracode"));
    let (Some(highest), Some(switch)) = (text("xhigh"), text("ultracode")) else {
        return picked;
    };
    if !asked || !has_switch {
        return picked;
    }
    let is_on = first("ultracode").is_some();
    let mut picked = picked;
    for option in &mut picked {
        if *option.id == *"effort" && is(&option.value, "ultracode") {
            option.value = Choice::TrimmedNonEmptyString(highest.clone());
        }
    }
    if !is_on {
        let value = Choice::Bool(true);
        picked.push(Selection { id: switch, value });
    }
    picked
}

/// The options asked for, as the model takes them, or why it does not
/// (`validateModelOptions`).
pub(super) fn validate(
    provider: &Provider,
    model: &str,
    picked: Vec<Selection>,
    descriptors: Option<&[Descriptor]>,
) -> Result<Vec<Selection>, AgentToolFailure> {
    let picked = with_legacy_ultracode(descriptors, picked);
    let mut problems = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for Selection { id: picked, value } in &picked {
        if seen.contains(&picked.as_str()) {
            problems.push(format!("Option {picked} was specified more than once."));
            continue;
        }
        seen.push(picked);
        let Some(descriptors) = descriptors else {
            continue;
        };
        match descriptors.iter().find(|option| id(option) == picked) {
            None => {
                let known: Vec<&str> = descriptors.iter().map(|o| id(o).as_str()).collect();
                let known = match known.is_empty() {
                    true => "none".to_owned(),
                    false => known.join(", "),
                };
                problems.push(format!(
                    "Unknown option {picked}; supported options: {known}."
                ));
            }
            Some(Descriptor::BooleanProviderOptionDescriptor(_)) => {
                if !matches!(value, Choice::Bool(_)) {
                    problems.push(format!("Option {picked} expects a boolean value."));
                }
            }
            Some(Descriptor::SelectProviderOptionDescriptor(option)) => {
                if !offers(option, value) {
                    let choices: Vec<&str> =
                        option.options.iter().map(|choice| &*choice.id).collect();
                    let choices = choices.join(", ");
                    problems.push(format!("Option {picked} must be one of: {choices}."));
                }
            }
        }
    }
    if problems.is_empty() {
        return Ok(picked);
    }
    let why = format!(
        "Model {model} on provider {} rejected options: {}",
        provider.instance_id,
        problems.join(" ")
    );
    Err(refusal("invalid_request", why))
}

/// The user's first starred model of the instance, or else the first that is
/// not hidden, in the user's order (`instanceDefaultModel`).
pub(super) fn default_model<'a>(
    provider: &'a Provider,
    settings: Option<&ServerSettings>,
) -> Option<&'a Model> {
    let preferences = settings
        .and_then(|settings| {
            let preferences = settings.provider_model_preferences.as_ref()?;
            let preferences = preferences.get(&provider.instance_id)?;
            Some((
                preferences.hidden_models.as_slice(),
                preferences.model_order.as_slice(),
            ))
        })
        .unwrap_or_default();
    let (hidden, order) = preferences;
    let mut rank: HashMap<&str, usize> = HashMap::new();
    for (index, slug) in order.iter().enumerate() {
        rank.insert(slug, index);
    }
    let mut visible: Vec<&Model> = { provider.models.iter() }
        .filter(|model| model.is_custom || !hidden.iter().any(|slug| *slug == *model.slug))
        .collect();
    visible.sort_by_key(|model| rank.get(&*model.slug).copied().unwrap_or(order.len()));

    let favorites = settings.and_then(|settings| settings.favorites.as_ref());
    let starred: Vec<&str> = { favorites.into_iter().flatten() }
        .filter(|favorite| favorite.provider == provider.instance_id)
        .map(|favorite| slug_of(provider, &favorite.model))
        .collect();
    let first = visible.iter().find(|model| starred.contains(&&*model.slug));
    first
        .or(visible.first())
        .copied()
        .or(provider.models.first())
}

/// An exact slug wins over an alias; a model that is not listed keeps its name
/// (`resolveModelFavoriteSlug`).
fn slug_of<'a>(provider: &'a Provider, model: &'a str) -> &'a str {
    if provider.models.iter().any(|listed| *listed.slug == *model) {
        return model;
    }
    let mut models = provider.models.iter();
    let alias = models.find(|listed| {
        let mut aliases = value(&listed.aliases).into_iter().flatten();
        aliases.any(|alias| **alias == *model)
    });
    alias.map_or(model, |listed| &listed.slug)
}
