//! What upstream does to settings it has read (`serverSettings.ts:100-180`,
//! `737-1010`).

use serde_json::{Value, json};

use crate::instances::instance_enabled;
use crate::schema::{self, Failed};
use crate::value::{Object, bool_at, object, object_mut, set, str_at};

/// A provider instance config's `enabled` moves to the instance; a disable
/// wins.
pub(crate) fn normalize_provider_instances(settings: &mut Value) {
    let Some(instances) = object_mut(settings, "providerInstances") else {
        return;
    };
    for instance in instances.values_mut() {
        let Some(configured) = instance.get("config").and_then(|c| bool_at(c, "enabled")) else {
            continue;
        };
        let own = bool_at(instance, "enabled");
        let resolved = own != Some(false) && configured && own.unwrap_or(configured);
        set(instance, "enabled", Value::Bool(resolved));
        if let Some(config) = instance.get_mut("config") {
            crate::value::remove(config, "enabled");
        }
    }
}

/// Older builds named these providers "Cursor" and "Grok".
pub(crate) fn migrate_provider_display_names(settings: &mut Value) -> bool {
    if bool_at(settings, "providerDisplayNamesMigrated") == Some(true) {
        return false;
    }
    if let Some(instances) = object_mut(settings, "providerInstances") {
        for instance in instances.values_mut() {
            let renamed = match (str_at(instance, "driver"), str_at(instance, "displayName")) {
                (Some("cursor"), Some("Cursor")) => "Grok Build",
                (Some("grok"), Some("Grok")) => "Grok Build (legacy ACP)",
                _ => continue,
            };
            set(instance, "displayName", json!(renamed));
        }
    }
    set(settings, "providerDisplayNamesMigrated", Value::Bool(true));
    true
}

/// `withIdleCompaction(settings, globalIdleCompaction(settings))`.
pub(crate) fn with_idle_compaction(settings: &mut Value) {
    let legacy = settings.get("compactIdleThreads");
    let mode = str_at(settings, "idleCompaction")
        .or_else(|| legacy.and_then(Value::as_str))
        .map_or_else(
            || {
                if legacy == Some(&Value::Bool(true)) {
                    "beforeCacheExpires".to_owned()
                } else {
                    "onReturn".to_owned()
                }
            },
            str::to_owned,
        );
    set_idle_compaction(settings, &mode);
}

pub(crate) fn set_idle_compaction(settings: &mut Value, mode: &str) {
    set(settings, "idleCompaction", json!(mode));
    set(
        settings,
        "compactIdleThreads",
        Value::Bool(mode == "beforeCacheExpires"),
    );
}

/// `deriveLegacyProjectOverrides`: the per-project records older clients read.
pub(crate) fn derive_legacy_project_overrides(settings: &mut Value) {
    let mut derived = [
        (
            "projectAgentBrowserAccessOverrides",
            "enableAgentBrowserAccess",
            Object::new(),
        ),
        ("projectAutoPullOverrides", "defaultAutoPull", Object::new()),
        (
            "projectScriptOverrides",
            "defaultProjectScripts",
            Object::new(),
        ),
    ];
    for (project, entry) in object(settings, "projectSettingsOverrides")
        .into_iter()
        .flatten()
    {
        for (_, field, record) in &mut derived {
            if let Some(value) = entry.get(*field) {
                record.insert(project.clone(), value.clone());
            }
        }
    }
    for (key, _, record) in derived {
        set(settings, key, Value::Object(record));
    }
}

/// `normalizeServerSettings`: through the schema once, then the repairs.
#[expect(dead_code, reason = "for the update methods")]
pub(crate) fn normalize(settings: &Value) -> Result<Value, Failed> {
    let wire = schema::encode("ServerSettings", settings)?;
    let mut settings = schema::decode("ServerSettings", &wire)?;
    normalize_provider_instances(&mut settings);
    with_idle_compaction(&mut settings);
    derive_legacy_project_overrides(&mut settings);
    Ok(settings)
}

/// A provider a thread of the old database ran on.
#[derive(Clone, Debug)]
pub(crate) struct ProviderUse {
    pub provider_name: String,
    pub provider_instance_id: Option<String>,
}

const HISTORY_RESTORED_DRIVERS: [&str; 2] = ["cursor", "opencode"];

/// `migrateLegacyProviderSettings`: the `providers` object of older files
/// becomes provider instances.
pub(crate) fn migrate_legacy_provider_settings(
    settings: &mut Value,
    legacy_providers: &Object,
    history: &[ProviderUse],
) {
    let used = |driver: &str| history.iter().any(|use_| use_.provider_name == driver);
    let used_instance = |id: &str| {
        history.iter().any(|use_| {
            use_.provider_instance_id
                .as_deref()
                .unwrap_or(&use_.provider_name)
                == id
        })
    };
    let mut instances = object(settings, "providerInstances")
        .cloned()
        .unwrap_or_default();
    for (id, instance) in &mut instances {
        if instance.get("enabled").is_none()
            && str_at(instance, "driver").is_some_and(|d| HISTORY_RESTORED_DRIVERS.contains(&d))
            && used_instance(id)
        {
            set(instance, "enabled", Value::Bool(true));
        }
    }

    let mut entries = legacy_providers.clone();
    for driver in HISTORY_RESTORED_DRIVERS {
        entries.entry(driver).or_insert_with(|| json!({}));
    }
    for (driver, blob) in &entries {
        if !schema::accepts("ProviderDriverKind", &json!(driver)) {
            continue;
        }
        let Some(blob) = blob.as_object() else {
            continue;
        };
        let mut config = blob.clone();
        let raw_enabled = config.shift_remove("enabled");
        if let Some(existing) = instances.get_mut(driver) {
            // Older builds saved enabled-only default instances and still read
            // config from the legacy blob.
            if existing.get("config").is_none()
                && str_at(existing, "driver") == Some(driver)
                && !config.is_empty()
            {
                set(existing, "config", Value::Object(config));
            }
            continue;
        }
        let enabled = raw_enabled.as_ref().and_then(Value::as_bool).or_else(|| {
            (HISTORY_RESTORED_DRIVERS.contains(&driver.as_str()) && used(driver)).then_some(true)
        });
        let default = instance_enabled(driver, Some(&json!({ "config": {} })));
        if config.is_empty() && enabled.is_none_or(|enabled| enabled == default) {
            continue;
        }
        let mut instance = json!({ "driver": driver });
        if let Some(enabled) = enabled {
            set(&mut instance, "enabled", Value::Bool(enabled));
        }
        set(&mut instance, "config", Value::Object(config));
        instances.insert(driver.clone(), instance);
    }
    set(settings, "providerInstances", Value::Object(instances));
}
