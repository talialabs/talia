//! What a change does to the settings: `applyServerSettingsPatch`
//! (`shared/serverSettings.ts`), `applyProviderInstanceMutation` and the
//! project updates (`serverSettings.ts`, `project/ProjectService.ts`).
//!
//! Patches are decoded by upstream's schema before they get here, so a key that
//! is present stands for a property that is not `undefined`.

use serde_json::{Value, json};

use crate::background;
use crate::migrate::{
    derive_legacy_project_overrides, global_idle_compaction, set_idle_compaction,
};
use crate::slots::host_key;
use crate::value::{Object, bool_at, object, object_mut, remove, set, str_at};

/// The fields of `ProjectSettingsOverrides`; any other key of an entry comes
/// from a newer build.
pub(crate) const PROJECT_OVERRIDE_KEYS: [&str; 30] = [
    "worktreeCleanup",
    "defaultModelSelection",
    "defaultRuntimeMode",
    "defaultThreadEnvMode",
    "newWorktreesStartFromOrigin",
    "worktreeSubmodules",
    "defaultAutoPull",
    "defaultProjectScripts",
    "enableAgentBrowserAccess",
    "enableAgentDeviceAccess",
    "textGenerationModelSelection",
    "threadTitleInstructions",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "reviewGuideInstructions",
    "sourceControlWritingStyle",
    "removeAgentCreditsOnMerge",
    "branchNamingMode",
    "branchNamePrefix",
    "branchNameInstructions",
    "pullRequestMergeMethod",
    "sidebarAutoSettleOnMerge",
    "sidebarAutoSettleAfterDays",
    "sidebarAutoSettleKeepPullRequests",
    "continueThreadsAfterServerUpdate",
    "responseStreamingMode",
    "speechProjectCustomWords",
    "providerInstances",
    "mcpServers",
    "disabledSkills",
];

/// Patch keys that are not merged into the settings as they are written.
const NOT_MERGED: [&str; 25] = [
    "migrateModelPreferences",
    "setModelFavorites",
    "setModelsHidden",
    "setProviderModelOrder",
    "providerModelPreferences",
    "automaticGitFetchInterval",
    "providerHealthRefreshInterval",
    "backgroundActivityProfile",
    "backgroundActivity",
    "worktreeCleanup",
    "usageLimitSources",
    "textGenerators",
    "secretProviders",
    "sourceControlHosts",
    "usagePriceOverrides",
    "usageModelAliases",
    "mcpServers",
    "removeProjectMcpServer",
    "rememberCodexMcpToolApproval",
    "revokeCodexMcpToolApprovals",
    "setAgentMcpServerOff",
    "projectSettingsOverrides",
    "projectAgentBrowserAccessOverrides",
    "projectAutoPullOverrides",
    "projectScriptOverrides",
];

/// Settings a patch replaces whole, where a merge would keep old keys.
const REPLACED: [&str; 11] = [
    "providerInstances",
    "defaultSidebarRowLayout",
    "defaultModelSelection",
    "fallbackModelSelection",
    "speechPostProcessingModelSelection",
    "defaultProjectScripts",
    "disabledSkills",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "automaticGitFetchInterval",
    "providerHealthRefreshInterval",
];

/// Records a patch changes entry by entry, `null` removing one.
const MERGED_BY_ENTRY: [&str; 5] = [
    "usageLimitSources",
    "secretProviders",
    "usagePriceOverrides",
    "usageModelAliases",
    "mcpServers",
];

/// `??`: the value unless it is missing or `null`.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// `deepMerge` (`shared/Struct.ts`).
fn deep_merge(current: &Value, patch: &Value) -> Value {
    let (Some(current), Some(patch)) = (current.as_object(), patch.as_object()) else {
        return patch.clone();
    };
    let mut next = current.clone();
    for (key, value) in patch {
        let merged = match next.get(key) {
            Some(existing) if existing.is_object() && value.is_object() => {
                deep_merge(existing, value)
            }
            _ => value.clone(),
        };
        next.insert(key.clone(), merged);
    }
    Value::Object(next)
}

fn entries(value: Option<&Value>) -> Object {
    value
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn items(value: Option<&Value>) -> Vec<Value> {
    value.and_then(Value::as_array).cloned().unwrap_or_default()
}

/// `translateLegacyProjectOverridePatch`: the per-setting records older
/// clients send become project entries.
fn translate_legacy_project_overrides(current: &Value, patch: &Object) -> Object {
    let legacy = [
        (
            "projectAgentBrowserAccessOverrides",
            "enableAgentBrowserAccess",
        ),
        ("projectAutoPullOverrides", "defaultAutoPull"),
        ("projectScriptOverrides", "defaultProjectScripts"),
    ];
    if legacy.iter().all(|(map, _)| !patch.contains_key(*map)) {
        return patch.clone();
    }
    let mut next = patch.clone();
    let canonical = entries(patch.get("projectSettingsOverrides"));
    let mut projects = canonical.clone();
    for (map, key) in legacy {
        let Some(Value::Object(values)) = next.shift_remove(map) else {
            continue;
        };
        for (project, value) in values {
            // Canonical entries outrank the old records.
            if canonical.contains_key(&project) {
                continue;
            }
            let held = present(projects.get(&project)).or_else(|| {
                object(current, "projectSettingsOverrides").and_then(|all| all.get(&project))
            });
            let mut entry = entries(held);
            if value.is_null() {
                entry.shift_remove(key);
            } else {
                entry.insert(key.to_owned(), value);
            }
            let entry = if entry.is_empty() {
                Value::Null
            } else {
                Value::Object(entry)
            };
            projects.insert(project, entry);
        }
    }
    next.insert(
        "projectSettingsOverrides".to_owned(),
        Value::Object(projects),
    );
    next
}

/// `mergeProjectSettingsOverridesPatch`, without the entries that end up empty.
fn merge_project_overrides(current: Option<&Value>, patch: &Object) -> Object {
    let mut next = entries(current);
    for (project, entry) in patch {
        if entry.is_null() {
            next.shift_remove(project);
            continue;
        }
        let stored = next.get(project);
        let mut merged = Object::new();
        // What a newer build stored stays; a new unknown key is not taken.
        for (keys, known) in [(stored, false), (Some(entry), true)] {
            for (key, value) in keys.and_then(Value::as_object).into_iter().flatten() {
                if PROJECT_OVERRIDE_KEYS.contains(&key.as_str()) == known {
                    merged.insert(key.clone(), value.clone());
                }
            }
        }
        // Older clients omit `providerInstances` when they replace an entry.
        if entry.get("providerInstances").is_none()
            && let Some(instances) = stored.and_then(|stored| stored.get("providerInstances"))
        {
            merged.insert("providerInstances".to_owned(), instances.clone());
        }
        next.insert(project.clone(), Value::Object(merged));
    }
    next.retain(|_, entry| !entry.as_object().is_some_and(Object::is_empty));
    next
}

fn merge_entries(current: Option<&Value>, patch: &Object) -> Value {
    let mut next = entries(current);
    for (id, config) in patch {
        if config.is_null() {
            next.shift_remove(id);
        } else {
            next.insert(id.clone(), config.clone());
        }
    }
    Value::Object(next)
}

/// Per host, a patched field replaces the saved one.
fn merge_source_control_hosts(current: Option<&Value>, patch: &Object) -> Value {
    let by_host = |tokens: Option<&Value>| -> Object {
        tokens
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(host, token)| (host_key(host), token.clone()))
            .collect()
    };
    let mut hosts = entries(current);
    for (kind, fields) in patch {
        let saved = current.and_then(|current| current.get(kind));
        let mut entry = entries(saved);
        for (field, value) in fields.as_object().into_iter().flatten() {
            entry.insert(field.clone(), value.clone());
        }
        // Older clients send the whole token map; a host missing from it keeps
        // its saved token. An empty map still clears them all.
        if let Some(tokens) = fields.get("tokens")
            && tokens.as_object().is_some_and(|tokens| !tokens.is_empty())
        {
            let mut merged = by_host(saved.and_then(|saved| saved.get("tokens")));
            merged.extend(by_host(Some(tokens)));
            entry.insert("tokens".to_owned(), Value::Object(merged));
        }
        hosts.insert(kind.clone(), Value::Object(entry));
    }
    Value::Object(hosts)
}

fn favorites(current: &Value, patch: &Object) -> Value {
    let initial = present(patch.get("favorites"))
        .or_else(|| present(current.get("favorites")))
        .or_else(|| {
            present(
                patch
                    .get("migrateModelPreferences")
                    .and_then(|m| m.get("favorites")),
            )
        })
        .cloned()
        .unwrap_or(Value::Null);
    let Some(changes) = patch.get("setModelFavorites").and_then(Value::as_array) else {
        return initial;
    };
    let mut list = items(Some(&initial));
    for change in changes {
        let same = |favorite: &Value| {
            str_at(favorite, "provider") == str_at(change, "provider")
                && str_at(favorite, "model") == str_at(change, "model")
        };
        if bool_at(change, "favorite") != Some(true) {
            list.retain(|favorite| !same(favorite));
        } else if !list.iter().any(same) {
            list.push(json!({ "provider": change["provider"], "model": change["model"] }));
        }
    }
    Value::Array(list)
}

fn model_preferences(current: &Value, patch: &Object) -> Value {
    let empty = || json!({ "hiddenModels": [], "modelOrder": [] });
    let mut preferences = present(patch.get("providerModelPreferences"))
        .or_else(|| present(current.get("providerModelPreferences")))
        .or_else(|| {
            present(
                patch
                    .get("migrateModelPreferences")
                    .and_then(|m| m.get("providerModelPreferences")),
            )
        })
        .cloned()
        .unwrap_or(Value::Null);
    let hidden_changes = items(patch.get("setModelsHidden"));
    if !hidden_changes.is_empty() {
        let mut updated = entries(Some(&preferences));
        for change in &hidden_changes {
            let provider = str_at(change, "provider").unwrap_or_default().to_owned();
            let mut own = updated.get(&provider).cloned().unwrap_or_else(empty);
            let mut hidden = items(own.get("hiddenModels"));
            hidden.retain(|model| *model != change["model"]);
            if bool_at(change, "hidden") == Some(true) {
                hidden.push(change["model"].clone());
            }
            set(&mut own, "hiddenModels", Value::Array(hidden));
            updated.insert(provider, own);
        }
        preferences = Value::Object(updated);
    }
    if let Some(order) = patch.get("setProviderModelOrder") {
        let provider = str_at(order, "provider").unwrap_or_default().to_owned();
        let mut own = preferences.get(&provider).cloned().unwrap_or_else(empty);
        set(&mut own, "modelOrder", order["modelOrder"].clone());
        let mut all = entries(Some(&preferences));
        all.insert(provider, own);
        preferences = Value::Object(all);
    }
    preferences
}

fn worktree_cleanup(current: &Value, next: &Value, patch: &Value) -> Value {
    if str_at(patch, "mode") != Some("custom") {
        return patch.clone();
    }
    let mut rules = Object::new();
    let storage = next.get("storageCleanup");
    for key in [
        "worktreeKeepWhen",
        "worktreeAfterDays",
        "worktreeSettledAfterDays",
        "worktreeOnMerge",
        "worktreeOnDelete",
        "worktreeUnchanged",
    ] {
        if let Some(value) = storage.and_then(|storage| storage.get(key)) {
            rules.insert(key.to_owned(), value.clone());
        }
    }
    let held = current
        .get("worktreeCleanup")
        .filter(|cleanup| str_at(cleanup, "mode") == Some("custom"))
        .and_then(|cleanup| cleanup.get("rules"));
    for layer in [held, patch.get("rules")] {
        rules.extend(entries(layer));
    }
    json!({ "mode": "custom", "rules": rules })
}

/// The `backgroundActivity` that the older fields of a patch stand for.
fn background_from_older_fields(patch: &Object, current: &Value) -> Option<Value> {
    let mut own = Object::new();
    for key in ["automaticGitFetchInterval", "providerHealthRefreshInterval"] {
        if let Some(value) = patch.get(key) {
            own.insert(key.to_owned(), value.clone());
        }
    }
    if let Some(profile) = patch.get("backgroundActivityProfile") {
        return Some(if own.is_empty() {
            json!({ "schemaVersion": 1, "profile": profile, "overrides": {} })
        } else {
            json!({ "schemaVersion": 1, "profile": "custom", "baseProfile": profile, "overrides": own })
        });
    }
    if own.is_empty() {
        return None;
    }
    let mut overrides = if str_at(current, "profile") == Some("custom") {
        entries(current.get("overrides"))
    } else {
        Object::new()
    };
    overrides.extend(own);
    Some(json!({
        "schemaVersion": 1,
        "profile": "custom",
        "baseProfile": background::base_profile(current),
        "overrides": overrides,
    }))
}

/// `patchedIdleCompaction`: a client from before the modes patches the switch.
fn patched_idle_compaction(current: &Value, patch: &Object) -> String {
    if let Some(mode) = patch.get("idleCompaction").and_then(Value::as_str) {
        return mode.to_owned();
    }
    match patch.get("compactIdleThreads") {
        None => global_idle_compaction(current),
        Some(Value::String(mode)) => mode.clone(),
        Some(Value::Bool(true)) => "beforeCacheExpires".to_owned(),
        Some(_) if global_idle_compaction(current) == "off" => "off".to_owned(),
        Some(_) => "onReturn".to_owned(),
    }
}

fn approvals(current: &Value, patch: &Object) -> Value {
    let key = |approval: &Value| {
        ["projectId", "instanceId", "server", "tool"]
            .map(|field| str_at(approval, field).map(str::to_owned))
    };
    let mut approvals = items(current.get("codexMcpToolApprovals"));
    if let Some(remembered) = patch.get("rememberCodexMcpToolApproval")
        && !approvals.iter().any(|held| key(held) == key(remembered))
    {
        approvals.push(remembered.clone());
    }
    let revoked = items(patch.get("revokeCodexMcpToolApprovals"));
    approvals.retain(|held| !revoked.iter().any(|other| key(other) == key(held)));
    Value::Array(approvals)
}

fn disabled_agent_servers(next: &mut Value, patch: &Object) {
    let Some(change) = patch.get("setAgentMcpServerOff") else {
        return;
    };
    let name = change["name"].clone();
    let off = bool_at(change, "off") == Some(true);
    let mut disabled = items(next.get("disabledAgentMcpServers"));
    if disabled.contains(&name) == off {
        return;
    }
    if off {
        disabled.push(name);
    } else {
        disabled.retain(|held| *held != name);
    }
    set(next, "disabledAgentMcpServers", Value::Array(disabled));
}

/// `setProjectMcpServer` with `null`: one server leaves a project's overrides.
fn remove_project_mcp_server(settings: &mut Value, removal: &Value) {
    let (Some(project), Some(name)) = (str_at(removal, "projectId"), str_at(removal, "name"))
    else {
        return;
    };
    let Some(entry) = object_mut(settings, "projectSettingsOverrides")
        .and_then(|projects| projects.get_mut(project))
    else {
        return;
    };
    if let Some(servers) = object_mut(entry, "mcpServers") {
        servers.shift_remove(name);
    }
}

/// `createModelSelection` of the text generator a patch names.
fn text_generation_selection(current: &Value, patch: &Value) -> Value {
    let held = current.get("textGenerationModelSelection");
    let pick = |key: &str| {
        patch
            .get(key)
            .or_else(|| held.and_then(|held| held.get(key)))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let replaces = patch.get("instanceId").is_some() || patch.get("model").is_some();
    let held_options = held.and_then(|held| held.get("options"));
    let options = match patch.get("options") {
        _ if replaces => items(patch.get("options")),
        None => items(held_options),
        Some(changes) if changes.as_array().is_some_and(Vec::is_empty) => Vec::new(),
        Some(changes) => {
            // A map by id, in the order ids were first seen.
            let mut merged = Object::new();
            for option in items(held_options).iter().chain(&items(Some(changes))) {
                let id = str_at(option, "id").unwrap_or_default().to_owned();
                merged.insert(id, option["value"].clone());
            }
            merged
                .into_iter()
                .map(|(id, value)| json!({ "id": id, "value": value }))
                .collect()
        }
    };
    let mut selection = json!({ "instanceId": pick("instanceId"), "model": pick("model") });
    if !options.is_empty() {
        set(&mut selection, "options", Value::Array(options));
    }
    selection
}

/// `applyServerSettingsPatch`.
pub(crate) fn apply(current: &Value, patch: &Value) -> Value {
    let patch = translate_legacy_project_overrides(current, &entries(Some(patch)));
    let merged: Object = patch
        .iter()
        .filter(|(key, _)| !NOT_MERGED.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut next = deep_merge(current, &Value::Object(merged));

    disabled_agent_servers(&mut next, &patch);
    set(&mut next, "favorites", favorites(current, &patch));
    set(
        &mut next,
        "providerModelPreferences",
        model_preferences(current, &patch),
    );
    if let Some(cleanup) = patch.get("worktreeCleanup") {
        let cleanup = worktree_cleanup(current, &next, cleanup);
        set(&mut next, "worktreeCleanup", cleanup);
    }
    let held_background = background::normalize_for_server(current);
    let background = match patch.get("backgroundActivity") {
        Some(change) => {
            let mut merged = deep_merge(&held_background, change);
            if let Some(overrides) = change.get("overrides") {
                set(&mut merged, "overrides", overrides.clone());
            }
            merged
        }
        None => background_from_older_fields(&patch, &held_background).unwrap_or(held_background),
    };
    set(&mut next, "backgroundActivity", background);
    for key in REPLACED {
        if let Some(value) = patch.get(key) {
            set(&mut next, key, value.clone());
        }
    }
    if let Some(directory) = patch.get("worktreesDirectory")
        && current.get("worktreesDirectory") != Some(directory)
    {
        let previous = items(current.get("previousWorktreesDirectories"));
        let mut kept = previous.clone();
        kept.retain(|held| held != directory);
        if let Some(held) = current.get("worktreesDirectory")
            && held.as_str() != Some("")
            && !previous.contains(held)
        {
            kept.push(held.clone());
        }
        set(
            &mut next,
            "previousWorktreesDirectories",
            Value::Array(kept),
        );
    }
    if let Some(hosts) = object_in(&patch, "sourceControlHosts") {
        let merged = merge_source_control_hosts(current.get("sourceControlHosts"), hosts);
        set(&mut next, "sourceControlHosts", merged);
    }
    if let Some(projects) = object_in(&patch, "projectSettingsOverrides") {
        let merged = merge_project_overrides(current.get("projectSettingsOverrides"), projects);
        set(&mut next, "projectSettingsOverrides", Value::Object(merged));
    }
    for key in MERGED_BY_ENTRY {
        if let Some(changes) = object_in(&patch, key) {
            let merged = merge_entries(current.get(key), changes);
            set(&mut next, key, merged);
        }
    }
    if let Some(changes) = object_in(&patch, "textGenerators") {
        // `{ update }` replaces a generator only while it exists.
        let changes: Object = changes
            .iter()
            .filter_map(|(id, entry)| match entry.get("update") {
                None => Some((id.clone(), entry.clone())),
                Some(update) => object(current, "textGenerators")
                    .is_some_and(|held| held.contains_key(id))
                    .then(|| (id.clone(), update.clone())),
            })
            .collect();
        let merged = merge_entries(current.get("textGenerators"), &changes);
        set(&mut next, "textGenerators", merged);
    }

    let activity = background::normalize(&next["backgroundActivity"]);
    let mut resolved = background::resolve(&activity);
    set_idle_compaction(&mut next, &patched_idle_compaction(current, &patch));
    set(
        &mut next,
        "codexMcpToolApprovals",
        approvals(current, &patch),
    );
    derive_legacy_project_overrides(&mut next);
    set(&mut next, "backgroundActivity", activity);
    for (key, from) in [
        ("automaticGitFetchInterval", "automaticGitFetchInterval"),
        (
            "providerHealthRefreshInterval",
            "providerHealthRefreshInterval",
        ),
        ("backgroundActivityProfile", "profile"),
    ] {
        if let Some(value) = resolved.shift_remove(from) {
            set(&mut next, key, value);
        }
    }
    if let Some(removal) = patch.get("removeProjectMcpServer") {
        remove_project_mcp_server(&mut next, removal);
    }
    if let Some(change) = patch.get("textGenerationModelSelection") {
        let selection = text_generation_selection(current, change);
        set(&mut next, "textGenerationModelSelection", selection);
    }
    next
}

fn object_in<'a>(patch: &'a Object, key: &str) -> Option<&'a Object> {
    patch.get(key).and_then(Value::as_object)
}

const NULLABLE_MODEL_SELECTION_KEYS: [&str; 5] = [
    "defaultModelSelection",
    "fallbackModelSelection",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "speechPostProcessingModelSelection",
];

const PROJECT_MODEL_SELECTION_KEYS: [&str; 4] = [
    "defaultModelSelection",
    "textGenerationModelSelection",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
];

/// `applyProviderInstanceMutation`; `defaults` are the default settings.
pub(crate) fn mutate_provider_instance(settings: &mut Value, mutation: &Value, defaults: &Value) {
    let Some(id) = str_at(mutation, "instanceId") else {
        return;
    };
    let mut instances = entries(settings.get("providerInstances"));
    if matches!(str_at(mutation, "operation"), Some("upsert" | "create")) {
        instances.insert(id.to_owned(), mutation["instance"].clone());
        set(settings, "providerInstances", Value::Object(instances));
        return;
    }
    let removed = instances.shift_remove(id);
    set(settings, "providerInstances", Value::Object(instances));
    // Resetting a built-in default keeps its per-project switches; a custom id
    // may be used again.
    let driver = removed
        .as_ref()
        .and_then(|removed| str_at(removed, "driver"));
    if driver.is_none_or(|driver| driver == id) {
        return;
    }
    // A new instance given the same id must not inherit anything that named
    // the removed one.
    let names = |selection: Option<&Value>| {
        selection.and_then(|selection| str_at(selection, "instanceId")) == Some(id)
    };
    for entry in object_mut(settings, "projectSettingsOverrides")
        .into_iter()
        .flat_map(|projects| projects.values_mut())
    {
        if let Some(own) = object_mut(entry, "providerInstances") {
            own.shift_remove(id);
        }
        for key in PROJECT_MODEL_SELECTION_KEYS {
            if names(entry.get(key)) {
                remove(entry, key);
            }
        }
    }
    for key in NULLABLE_MODEL_SELECTION_KEYS {
        if names(settings.get(key)) {
            set(settings, key, Value::Null);
        }
    }
    if let Some(favorites) = settings.get_mut("favorites").and_then(Value::as_array_mut) {
        favorites.retain(|favorite| str_at(favorite, "provider") != Some(id));
    }
    if let Some(preferences) = object_mut(settings, "providerModelPreferences") {
        preferences.shift_remove(id);
    }
    if names(settings.get("textGenerationModelSelection")) {
        set(
            settings,
            "textGenerationModelSelection",
            defaults["textGenerationModelSelection"].clone(),
        );
    }
}

/// A project's entry with `values` set and the `removed` keys inherited again
/// (`ProjectService.saveProjectSettings`).
pub(crate) fn update_project(
    settings: &mut Value,
    project: &str,
    values: &Object,
    removed: &[&str],
) {
    let mut projects = entries(settings.get("projectSettingsOverrides"));
    let mut entry = entries(projects.get(project));
    entry.extend(values.clone());
    for key in removed {
        entry.shift_remove(*key);
    }
    projects.insert(project.to_owned(), Value::Object(entry));
    set(
        settings,
        "projectSettingsOverrides",
        Value::Object(projects),
    );
}

/// The patch of `setProjectMcpServer`: one server of a project's own is added,
/// replaced or, with `None`, removed.
pub(crate) fn project_mcp_server(
    settings: &Value,
    project: &str,
    name: &str,
    server: Option<Value>,
) -> Value {
    let Some(server) = server else {
        return json!({ "removeProjectMcpServer": { "projectId": project, "name": name } });
    };
    let all = object(settings, "projectSettingsOverrides");
    let mut entry = entries(all.and_then(|all| all.get(project)));
    let mut servers = entries(entry.get("mcpServers"));
    servers.shift_remove(name);
    servers.insert(name.to_owned(), server);
    entry.insert("mcpServers".to_owned(), Value::Object(servers));
    json!({ "projectSettingsOverrides": { project: entry } })
}

/// The patch that drops a deleted project's entry
/// (`deletedProjectOverridePatch`): the cleanup of its worktrees stays.
pub(crate) fn deleted_project(settings: &Value, project: &str) -> Value {
    let entry = object(settings, "projectSettingsOverrides")
        .and_then(|projects| projects.get(project))
        .map_or(Value::Null, deleted_entry);
    json!({ "projectSettingsOverrides": { project: entry } })
}

/// What is left of a deleted project's entry: how the worktrees of its threads
/// are cleaned up.
fn deleted_entry(entry: &Value) -> Value {
    entry.get("worktreeCleanup").map_or(
        Value::Null,
        |cleanup| json!({ "worktreeCleanup": cleanup, "providerInstances": {} }),
    )
}

/// The change `ProjectSettingsOverrideSweep.ts` makes: an entry without a
/// project goes, one of a deleted project keeps what [`deleted_entry`] says.
/// `projects` holds every project and whether it is deleted. `None` when there
/// is nothing to change.
pub(crate) fn sweep(settings: &Value, projects: &[(String, bool)]) -> Option<Value> {
    let entries = object(settings, "projectSettingsOverrides")?;
    let changed: Object = entries
        .iter()
        .filter_map(|(id, entry)| {
            let project = projects.iter().find(|(project, _)| project == id);
            let left = match project {
                Some((_, false)) => return None,
                Some((_, true)) => deleted_entry(entry),
                None => Value::Null,
            };
            (left != *entry).then(|| (id.clone(), left))
        })
        .collect();
    (!changed.is_empty()).then(|| json!({ "projectSettingsOverrides": changed }))
}

#[cfg(test)]
mod tests {
    use super::PROJECT_OVERRIDE_KEYS;

    #[test]
    fn knows_the_fields_upstreams_entries_have() {
        let theirs: Vec<String> =
            serde_json::from_str(include_str!("../tests/upstream/override-keys.json"))
                .unwrap_or_default();
        assert_eq!(theirs, PROJECT_OVERRIDE_KEYS);
    }
}
