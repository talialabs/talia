//! What upstream does to settings it has read (`serverSettings.ts:100-180`,
//! `737-1010`).

use serde_json::{Value, json};

use crate::instances::instance_enabled;
use crate::schema::{self, Failed};
use crate::slots::{SECRET_REDACTED, read_field_values, source_control_secret_name};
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

/// `globalIdleCompaction`.
pub(crate) fn global_idle_compaction(settings: &Value) -> String {
    let legacy = settings.get("compactIdleThreads");
    str_at(settings, "idleCompaction")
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
        )
}

/// `withIdleCompaction(settings, globalIdleCompaction(settings))`.
pub(crate) fn with_idle_compaction(settings: &mut Value) {
    let mode = global_idle_compaction(settings);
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

/// A project row of the old database.
#[derive(Clone, Debug)]
pub(crate) struct ProjectRow {
    pub project_id: String,
    pub default_model_selection: Option<String>,
    pub default_thread_env_mode: Option<String>,
    pub auto_pull: bool,
    pub scripts: String,
}

/// `JSON.parse` then the schema, `None` when either refuses.
fn from_json_string(name: &'static str, text: &str) -> Option<Value> {
    schema::decode(name, &talia_json::parse(text).ok()?).ok()
}

/// `foldLegacyProjectSettings`: per-project settings kept in project rows and
/// in three maps become `projectSettingsOverrides`, once. Says whether it did.
pub(crate) fn fold_legacy_project_settings(settings: &mut Value, rows: &[ProjectRow]) -> bool {
    if bool_at(settings, "projectSettingsFolded") == Some(true) {
        return false;
    }
    let legacy = |key: &str| object(settings, key).cloned().unwrap_or_default();
    let browser = legacy("projectAgentBrowserAccessOverrides");
    let auto_pull = legacy("projectAutoPullOverrides");
    let scripts = legacy("projectScriptOverrides");
    if rows.is_empty() && browser.is_empty() && auto_pull.is_empty() && scripts.is_empty() {
        return false;
    }
    let mut entries = object(settings, "projectSettingsOverrides")
        .cloned()
        .unwrap_or_default();
    let mut put = |project: &str, key: &str, value: Value| {
        let entry = entries.entry(project).or_insert_with(|| json!({}));
        if entry.get(key).is_none() {
            set(entry, key, value);
        }
    };
    for (project, value) in browser {
        put(&project, "enableAgentBrowserAccess", value);
    }
    for (project, value) in auto_pull {
        put(&project, "defaultAutoPull", value);
    }
    // A stored `null` resets to the machine's defaults, so the project's own
    // scripts must not come back.
    let mut reset = Vec::new();
    for (project, value) in scripts {
        if value.is_null() {
            reset.push(project);
        } else {
            put(&project, "defaultProjectScripts", value);
        }
    }
    for row in rows {
        let project = row.project_id.as_str();
        let model = row.default_model_selection.as_deref().unwrap_or("null");
        if let Some(model) = from_json_string("ModelSelection", model) {
            put(project, "defaultModelSelection", model);
        }
        if let Some(mode @ ("local" | "worktree")) = row.default_thread_env_mode.as_deref() {
            put(project, "defaultThreadEnvMode", json!(mode));
        }
        if row.auto_pull {
            put(project, "defaultAutoPull", Value::Bool(true));
        }
        if let Some(scripts) = decode_scripts(&row.scripts)
            && !scripts.is_empty()
            && !reset.iter().any(|reset| reset == project)
        {
            put(project, "defaultProjectScripts", Value::Array(scripts));
        }
    }
    entries.retain(|_, entry| entry.as_object().is_none_or(|entry| !entry.is_empty()));
    set(settings, "projectSettingsOverrides", Value::Object(entries));
    set(settings, "projectSettingsFolded", Value::Bool(true));
    derive_legacy_project_overrides(settings);
    true
}

fn decode_scripts(text: &str) -> Option<Vec<Value>> {
    let Ok(Value::Array(scripts)) = talia_json::parse(text) else {
        return None;
    };
    scripts
        .iter()
        .map(|script| schema::decode("ProjectScript", script).ok())
        .collect()
}

/// A secret that moves to its new name.
#[derive(Debug)]
pub(crate) struct SecretMove {
    pub from: String,
    pub to: String,
}

/// `migrateLegacySourceControlSettings`: the `bitbucket` and `github` objects
/// of older files become source control hosts.
pub(crate) fn migrate_legacy_source_control(
    settings: &mut Value,
    legacy: &Value,
) -> Vec<SecretMove> {
    let mut hosts = object(settings, "sourceControlHosts")
        .cloned()
        .unwrap_or_default();
    let mut moves = Vec::new();
    if let Some(bitbucket) = legacy.get("bitbucket")
        && !hosts.contains_key("bitbucket")
    {
        hosts.insert("bitbucket".to_owned(), bitbucket.clone());
        for (field, from) in [
            ("accessToken", "bitbucket-access-token"),
            ("apiToken", "bitbucket-api-token"),
        ] {
            if str_at(bitbucket, field) == Some(SECRET_REDACTED) {
                moves.push(SecretMove {
                    from: from.to_owned(),
                    to: source_control_secret_name("bitbucket", field, None),
                });
            }
        }
    }
    if let Some(github) = legacy.get("github")
        && !hosts.contains_key("github")
    {
        hosts.insert("github".to_owned(), github.clone());
        let tokens = github
            .get("tokens")
            .map(read_field_values)
            .unwrap_or_default();
        for (host, value) in tokens {
            let Some(host) = host.filter(|_| value == SECRET_REDACTED) else {
                continue;
            };
            moves.push(SecretMove {
                from: format!(
                    "github-token-{}",
                    crate::slots::encode(&crate::slots::host_key(&host))
                ),
                to: source_control_secret_name("github", "tokens", Some(&host)),
            });
        }
    }
    set(settings, "sourceControlHosts", Value::Object(hosts));
    moves
}
