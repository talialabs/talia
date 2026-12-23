//! `orchestrator_capabilities` (`capabilities` of
//! `mcp/OrchestratorMcpService.ts`): the agents and models a caller may
//! delegate to.

use std::collections::HashSet;

use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use talia_contracts::{
    ProviderOptionDescriptor as Descriptor, ServerProviderAuthStatus as AuthStatus,
    ServerProviderModel as Model, ServerProviderState as State,
};
use talia_kernel::AgentToolFailure;
use talia_kernel::ProviderSnapshot as Provider;
use talia_model::*;
use talia_prims::js;
use talia_rules as rules;
use unicode_normalization::UnicodeNormalization as _;

use super::folder::with_folder_models;
use super::{missing, modes, provider};
use crate::Delegation;
use crate::support::value;

/// How many models a large catalog lists.
const LISTED: usize = 8;
/// Drivers whose catalogs are small enough to list whole.
const FULL_CATALOG: [&str; 3] = ["codex", "claudeAgent", "muse"];

fn folded(text: &str) -> String {
    js::to_lower_case(&text.nfd().collect::<String>())
}

/// `visibleModels`: those the user has not hidden, in their order.
fn visible<'a>(provider: &'a Provider, settings: Option<&ServerSettings>) -> Vec<&'a Model> {
    let preferences = settings
        .and_then(|settings| settings.provider_model_preferences.as_ref())
        .and_then(|preferences| preferences.get(&provider.instance_id));
    let hidden = |model: &Model| {
        preferences.is_some_and(|it| {
            { it.hidden_models.iter() }.any(|slug| slug.as_str() == model.slug.as_str())
        })
    };
    let rank = |model: &&Model| {
        preferences.map_or(0, |it| {
            let at =
                { it.model_order.iter() }.position(|slug| slug.as_str() == model.slug.as_str());
            at.unwrap_or(it.model_order.len())
        })
    };
    let mut models: Vec<&Model> = { provider.models.iter() }
        .filter(|model| model.is_custom || !hidden(model))
        .collect();
    models.sort_by_key(rank);
    models
}

/// `listCapabilityModels`: the models named and how many are left out.
fn listed<'a>(
    provider: &'a Provider,
    visible: &[&'a Model],
    pinned: impl Fn(&Model) -> bool,
    terms: &[String],
) -> (Vec<&'a Model>, usize) {
    let display = value(&provider.display_name).map_or("", |name| name.as_str());
    let provider_text = folded(&format!(
        "{} {} {display}",
        provider.instance_id, provider.driver
    ));
    // Whole ids like "codex-work" and their parts both name the provider.
    let words: HashSet<&str> = provider_text
        .split_whitespace()
        .chain(provider_text.split(|c: char| !c.is_alphanumeric()))
        .collect();
    let text = |model: &Model| {
        let sub = value(&model.sub_provider).map_or("", |name| name.as_str());
        folded(&format!("{} {} {sub}", model.slug, model.name))
    };
    // Part of a provider word names the provider unless a model matches it.
    let model_terms: Vec<&String> = terms
        .iter()
        .filter(|term| {
            !words.contains(term.as_str())
                && (!provider_text.contains(term.as_str())
                    || visible
                        .iter()
                        .any(|model| text(model).contains(term.as_str())))
        })
        .collect();
    if !model_terms.is_empty() {
        let matches: Vec<&Model> = visible
            .iter()
            .filter(|model| {
                let text = text(model);
                model_terms.iter().all(|term| text.contains(term.as_str()))
            })
            .copied()
            .collect();
        let omitted = matches.len().saturating_sub(LISTED);
        return (matches.into_iter().take(LISTED).collect(), omitted);
    }
    let current = visible
        .iter()
        .filter(|model| value(&model.is_legacy) != Some(&true));
    let all = FULL_CATALOG.contains(&provider.driver.as_str());
    let shown: HashSet<&str> = current
        .take(if all { usize::MAX } else { LISTED })
        .map(|model| model.slug.as_str())
        .collect();
    let models: Vec<&Model> = visible
        .iter()
        .filter(|model| pinned(model) || shown.contains(model.slug.as_str()))
        .copied()
        .collect();
    let omitted = visible.len() - models.len();
    (models, omitted)
}

/// `capabilityModelOption`: the id, the values and the one in force.
fn option(descriptor: &Descriptor) -> Value {
    match descriptor {
        Descriptor::BooleanProviderOptionDescriptor(option) => {
            let mut said = json!({ "id": option.id, "values": [false, true] });
            if let Some(current) = value(&option.current_value) {
                said["default"] = json!(current);
            }
            said
        }
        Descriptor::SelectProviderOptionDescriptor(option) => {
            let values: Vec<&str> = option.options.iter().map(|it| it.id.as_str()).collect();
            let mut said = json!({ "id": option.id, "values": values });
            let chosen = value(&option.current_value).or_else(|| {
                let mut choices = option.options.iter();
                let by_default = choices.find(|it| value(&it.is_default) == Some(&true));
                by_default.map(|it| &it.id)
            });
            if let Some(chosen) = chosen {
                said["default"] = json!(chosen);
            }
            said
        }
    }
}

/// Whether the user starred the model (`resolveModelFavoriteSlug`).
fn favorite(provider: &Provider, model: &Model, settings: Option<&ServerSettings>) -> bool {
    let favorites = settings.and_then(|settings| settings.favorites.as_ref());
    favorites.into_iter().flatten().any(|favorite| {
        if favorite.provider != provider.instance_id {
            return false;
        }
        let named = favorite.model.as_str();
        let slug = { provider.models.iter() }
            .find(|listed| listed.slug.as_str() == named)
            .or_else(|| {
                provider.models.iter().find(|listed| {
                    let mut aliases = value(&listed.aliases).into_iter().flatten();
                    aliases.any(|alias| alias.as_str() == named)
                })
            })
            .map_or(named, |listed| listed.slug.as_str());
        slug == model.slug.as_str()
    })
}

impl Delegation {
    pub(super) async fn capabilities_of(
        &self,
        caller: Option<&Thread>,
        runtime_mode: RuntimeMode,
        interaction_mode: ProviderInteractionMode,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        let services = self.services();
        let adapters = services.adapters.get().ok_or_else(missing)?;
        let snapshots = services.providers.get().ok_or_else(missing)?;
        let settings = services.settings.get().map(|settings| settings.current());
        let settings = settings.as_deref();
        let capable: HashSet<ProviderInstanceId> = adapters.list().await.into_iter().collect();
        let enabled = |instance: &ProviderInstanceId| {
            settings.is_none_or(|settings| {
                caller.is_none_or(|caller| {
                    rules::resolve_project_provider_instance_enabled(
                        settings,
                        Some(caller.project_id.as_str()),
                        instance.as_str(),
                    )
                })
            })
        };
        let mut providers = snapshots.current();
        let refresh = arguments.get("refresh").and_then(Value::as_bool) == Some(true);
        // Health is only looked at while a client watches, so a failing one is
        // checked again here. `refresh` looks at every one of them again, also
        // one that was not installed (`providerRegistry.refresh()`).
        let stale: Vec<ProviderInstanceId> = providers
            .iter()
            .filter(|it| {
                refresh
                    || it.enabled
                        && it.installed
                        && (matches!(it.status, State::Error)
                            || it.auth.status == AuthStatus::Unauthenticated)
                        && enabled(&it.instance_id)
                        && capable.contains(&it.instance_id)
            })
            .map(|it| it.instance_id.clone())
            .collect();
        if !stale.is_empty() {
            join_all(stale.iter().map(|instance| snapshots.refresh(instance))).await;
            providers = snapshots.current();
        }
        let folder = match caller {
            Some(caller) => self.folder_of(caller).await,
            None => None,
        };
        if let Some(folder) = &folder {
            let is_known = |found: &Provider| {
                let mut folders = found.workspace_snapshots.iter().flatten();
                folders.any(|snapshot| snapshot.cwd.as_str() == folder)
            };
            let mut unscanned = providers
                .iter()
                .filter(|it| it.enabled && (refresh || !is_known(it)))
                .map(|it| it.instance_id.clone())
                .collect::<Vec<_>>()
                .into_iter();
            // A fresh scan drops what the others know of the folder, so it goes
            // first and alone.
            if refresh && let Some(first) = unscanned.next() {
                providers = snapshots.rescan_folder(&first, folder).await;
            }
            let rest: Vec<ProviderInstanceId> = unscanned.collect();
            if !rest.is_empty() {
                let scans = rest
                    .iter()
                    .map(|instance| snapshots.refresh_folder(instance, folder));
                join_all(scans).await;
                providers = snapshots.current();
            }
        }
        let providers = with_folder_models(providers, folder.as_deref());

        let search = arguments.get("search").and_then(Value::as_str);
        let terms: Vec<String> = folded(search.unwrap_or_default())
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let inherited = caller.map(|caller| &caller.model_selection);
        let described = providers
            .iter()
            .find(|it| inherited.is_some_and(|own| own.instance_id == it.instance_id))
            .and_then(|it| {
                it.models.iter().find(|model| {
                    inherited.is_some_and(|own| own.model.as_str() == model.slug.as_str())
                })
            })
            .and_then(provider::options);
        let inherited_options: Vec<_> = inherited
            .and_then(|inherited| inherited.options.as_ref())
            .into_iter()
            .flat_map(|options| &options.0)
            .filter(|picked| {
                described.is_none_or(|known| {
                    known
                        .iter()
                        .any(|option| *provider::id(option) == picked.id)
                })
            })
            .collect();

        let providers: Vec<Value> = providers
            .iter()
            .map(|found| {
                let checked = match enabled(&found.instance_id) {
                    true => found.clone(),
                    false => Provider {
                        enabled: false,
                        ..found.clone()
                    },
                };
                let constraints =
                    provider::constraints(&checked, capable.contains(&found.instance_id));
                let pinned = |model: &Model| {
                    model.is_custom
                        || inherited.is_some_and(|inherited| {
                            inherited.instance_id == found.instance_id
                                && inherited.model.as_str() == model.slug.as_str()
                        })
                        || favorite(found, model, settings)
                };
                let shown = visible(found, settings);
                let (models, omitted) = listed(found, &shown, pinned, &terms);
                let models: Vec<Value> = models
                    .into_iter()
                    .map(|model| {
                        let mut said = json!({ "id": model.slug });
                        if js::to_lower_case(&model.name) != js::to_lower_case(&model.slug) {
                            said["label"] = json!(model.name);
                        }
                        let options = provider::options(model).unwrap_or_default();
                        if !options.is_empty() {
                            said["options"] = options.iter().map(option).collect();
                        }
                        if favorite(found, model, settings) {
                            said["favorite"] = json!(true);
                        }
                        said
                    })
                    .collect();
                let display = value(&found.display_name);
                let mut said = json!({
                    "providerInstanceId": found.instance_id,
                    "driverKind": found.driver,
                    "displayName": display,
                    "models": models,
                    "canRunChildTask": constraints.is_empty(),
                    "canRunCrossProviderChildTask": constraints.is_empty(),
                    "constraints": constraints,
                });
                if omitted > 0 {
                    said["omittedModels"] = json!(omitted);
                }
                let offered = modes::supported(found);
                if !offered.is_empty() {
                    said["runtimeModes"] = json!(offered);
                }
                said
            })
            .collect();

        Ok(json!({
            "parentThreadId": caller.map(|caller| &caller.id),
            "inheritedProviderInstanceId": inherited.map(|inherited| &inherited.instance_id),
            "inheritedModel": inherited.map(|inherited| &inherited.model),
            "inheritedOptions": inherited_options,
            "runtimeMode": runtime_mode,
            "interactionMode": interaction_mode,
            "providers": providers,
            "features": {
                "appOwnedSubagents": true,
                "asyncPolling": true,
                "cancellation": true,
                "batchThreadCreation": true,
                "threadManagement": true,
                "incrementalThreadRead": true,
                "scheduledTasks": true,
                "maxBatchThreads": 20,
            },
        }))
    }
}
