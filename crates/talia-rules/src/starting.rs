//! The model a new thread starts on when its caller names none and has no
//! thread to take one from (`resolveProjectSettings`,
//! `resolveNewThreadModelSelection`).

use crate::{exhausted_usage_window, resolve_project_provider_instance_enabled};
use talia_contracts::{ServerProviderAuthStatus, ServerProviderAvailability};
use talia_contracts::{ServerProvidersItem, ServerSettings};
use talia_model::ModelSelection;

/// Whether a project's own default still names a model a composer would offer:
/// on a provider the project has on, and not hidden. Otherwise it counts as
/// none and the server's default applies (`resolveProjectOverrides`).
#[must_use]
pub fn project_model_offered(
    settings: &ServerSettings,
    project: &str,
    own: &ModelSelection,
) -> bool {
    let instance = own.instance_id.as_str();
    if !resolve_project_provider_instance_enabled(settings, Some(project), instance) {
        return false;
    }
    let preferences = settings.provider_model_preferences.as_ref();
    let hidden = preferences
        .and_then(|all| all.get(&own.instance_id))
        .is_some_and(|it| {
            it.hidden_models
                .iter()
                .any(|model| *model == own.model.as_str())
        });
    // A custom model stays on offer when it is listed as hidden.
    let config = settings.provider_instances.get(&own.instance_id);
    let config = config.and_then(|instance| instance.config.as_ref());
    let custom = config.and_then(|config| config["customModels"].as_array());
    let is_custom = custom.into_iter().flatten().any(|entry| {
        let slug = entry.as_str().or_else(|| entry["slug"].as_str());
        slug.is_some_and(|slug| talia_prims::js::trim(slug) == own.model.as_str())
    });
    !hidden || is_custom
}

/// The fallback model in place of `default` while the default's account is used
/// up and the fallback's can take the thread.
#[must_use]
pub fn model_with_room(
    settings: &ServerSettings,
    project: &str,
    providers: &[ServerProvidersItem],
    now: i64,
    default: ModelSelection,
) -> ModelSelection {
    let entry = |selection: &ModelSelection| {
        let instance = &selection.instance_id;
        providers.iter().find(|it| it.instance_id == *instance)
    };
    let is_used_up = |provider: &ServerProvidersItem, selection: &ModelSelection| {
        exhausted_usage_window(provider, now, selection.model.as_str()).is_some()
    };
    let Some(fallback) = settings.fallback_model_selection.as_ref() else {
        return default;
    };
    let takes_it = entry(&default).is_some_and(|it| is_used_up(it, &default))
        && entry(fallback).is_some_and(|it| {
            it.enabled
                && it.installed
                && it.auth.status != ServerProviderAuthStatus::Unauthenticated
                && it.availability.flatten() != Some(ServerProviderAvailability::Unavailable)
                && !is_used_up(it, fallback)
        })
        && resolve_project_provider_instance_enabled(
            settings,
            Some(project),
            fallback.instance_id.as_str(),
        );
    match takes_it {
        true => fallback.clone(),
        false => default,
    }
}
