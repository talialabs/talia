//! Whether a provider instance is enabled, on the machine and for a project
//! (`contracts/settings.ts`).

use serde_json::Value;
use talia_model::ServerSettings;

/// The drivers that are off until someone turns them on.
const DEFAULT_DISABLED_DRIVERS: [&str; 7] = [
    "cursor",
    "fx",
    "kiro",
    "muse",
    "pi",
    "opencode",
    "antigravity",
];

/// `resolveProviderInstanceEnabled`. `config` is the driver's own settings,
/// which can hold an `enabled` flag of their own.
#[must_use]
pub fn resolve_provider_instance_enabled(
    driver: &str,
    enabled: Option<bool>,
    config: Option<&Value>,
) -> bool {
    if driver == "grok" {
        return false;
    }
    let config_enabled = config.and_then(|config| config.get("enabled")?.as_bool());
    if enabled == Some(false) || config_enabled == Some(false) {
        return false;
    }
    enabled
        .or(config_enabled)
        .unwrap_or_else(|| !DEFAULT_DISABLED_DRIVERS.contains(&driver))
}

fn project_override(
    settings: &ServerSettings,
    project_id: &str,
    instance_id: &str,
) -> Option<bool> {
    settings
        .project_settings_overrides
        .get(project_id)?
        .provider_instances
        .as_ref()?
        .get(instance_id)?
        .enabled
}

/// `resolveProjectProviderInstanceEnabled`.
#[must_use]
pub fn resolve_project_provider_instance_enabled(
    settings: &ServerSettings,
    project_id: Option<&str>,
    instance_id: &str,
) -> bool {
    let machine = settings.provider_instances.get(instance_id);
    if machine.is_some_and(|instance| instance.driver == "grok") {
        return false;
    }
    if let Some(enabled) =
        project_id.and_then(|project| project_override(settings, project, instance_id))
    {
        return enabled;
    }
    match machine {
        Some(instance) => resolve_provider_instance_enabled(
            &instance.driver,
            instance.enabled,
            instance.config.as_ref(),
        ),
        None => matches!(instance_id, "codex" | "claudeAgent"),
    }
}

/// Whether a message for this instance is refused in this project
/// (`Orchestrator.ts`, `instanceDisabledForProject`).
#[must_use]
pub fn instance_disabled_for_project(
    settings: &ServerSettings,
    project_id: &str,
    instance_id: &str,
) -> bool {
    if let Some(enabled) = project_override(settings, project_id, instance_id) {
        return !enabled;
    }
    settings
        .provider_instances
        .get(instance_id)
        .is_some_and(|instance| {
            !resolve_provider_instance_enabled(
                &instance.driver,
                instance.enabled,
                instance.config.as_ref(),
            )
        })
}
