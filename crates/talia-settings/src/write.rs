//! From changed settings to disk (`updateAndPersistSettings`,
//! `serverSettings.ts:1380-1663`, and `settingsSecrets.ts`): what a client
//! echoed back is restored, secrets move to the secret files, the file is
//! replaced.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{Value, json};
use url::Url;

use crate::client::redact_url;
use crate::error::ServerSettingsError;
use crate::file;
use crate::mcp;
use crate::migrate::normalize;
use crate::secret_store::SecretFiles;
use crate::service::materialize;
use crate::slots::{
    Mapped, SECRET_REDACTED, SecretSlot, is_secret_reference, map_secret_values, map_secrets,
};
use crate::value::{Object, object, object_mut, set, str_at};

fn keep(slot: SecretSlot) -> Mapped {
    Mapped {
        value: slot.value,
        redacted: slot.redacted,
    }
}

/// `withEchoedSecretReferences`: a client shown a reference as a saved secret
/// sends that marker back; it keeps the reference.
fn keep_references(current: &Value, next: &mut Value) {
    let mut references = HashMap::new();
    map_secret_values(&mut current.clone(), &mut |value, name| {
        if is_secret_reference(value) {
            references.insert(name.to_owned(), value.clone());
        }
        value.clone()
    });
    if references.is_empty() {
        return;
    }
    map_secret_values(next, &mut |value, name| {
        references
            .get(name)
            .filter(|_| value.as_str() == Some(SECRET_REDACTED))
            .unwrap_or(value)
            .clone()
    });
}

/// `withEchoedObservabilityUrls`: the redacted form of a saved URL keeps it.
fn keep_urls(current: &Value, next: &mut Value) {
    let Some(urls) = object_mut(next, "observability") else {
        return;
    };
    for (key, url) in urls {
        let Some(saved) = current
            .get("observability")
            .and_then(|saved| str_at(saved, key))
        else {
            continue;
        };
        if url.as_str() != Some(saved) && url.as_str() == Some(redact_url(saved).as_str()) {
            *url = json!(saved);
        }
    }
}

/// The form two spellings of one address share: `URL`'s, without a trailing
/// slash on the path.
fn destination(url: Option<&Value>) -> Option<Value> {
    let Some(mut parsed) = url
        .and_then(Value::as_str)
        .and_then(|url| Url::parse(url).ok())
    else {
        return url.cloned();
    };
    if !parsed.cannot_be_a_base() {
        let path = parsed.path().trim_end_matches('/').to_owned();
        parsed.set_path(&path);
    }
    Some(json!(String::from(parsed)))
}

/// Clears a kept secret of `entry` when the address it is sent to is no longer
/// the one of `previous`. A newly entered secret stays.
fn rebind(entry: &mut Value, previous: Option<&Value>, secret: &str, url: &str) {
    let Some(previous) = previous.filter(|previous| !previous.is_null()) else {
        return;
    };
    let value = entry.get(secret);
    let saved = previous.get(secret);
    let kept = value.and_then(Value::as_str) == Some(SECRET_REDACTED)
        || value.zip(saved).is_some_and(|(value, saved)| {
            is_secret_reference(value)
                && is_secret_reference(saved)
                && value.get("provider") == saved.get("provider")
                && value.get("reference") == saved.get("reference")
        });
    if kept && destination(previous.get(url)) != destination(entry.get(url)) {
        set(entry, secret, json!(""));
    }
}

/// `withoutRedirectedSecrets`: a saved secret goes only to the address it was
/// saved for.
fn drop_redirected(current: &Value, next: &mut Value) {
    for (id, instance) in object_mut(next, "providerInstances").into_iter().flatten() {
        if str_at(instance, "driver") != Some("opencode") {
            continue;
        }
        let previous = object(current, "providerInstances")
            .and_then(|all| all.get(id))
            .filter(|previous| str_at(previous, "driver") == Some("opencode"))
            .and_then(|previous| previous.get("config"))
            .filter(|config| config.is_object());
        if let Some(config) = instance.get_mut("config").filter(|c| c.is_object()) {
            rebind(config, previous, "serverPassword", "serverUrl");
        }
    }
    for (key, secret, url) in [
        ("usageLimitSources", "managementKey", "url"),
        ("textGenerators", "apiKey", "baseUrl"),
    ] {
        for (id, entry) in object_mut(next, key).into_iter().flatten() {
            let previous = object(current, key).and_then(|all| all.get(id));
            rebind(entry, previous, secret, url);
        }
    }
    let hosts: HashMap<&str, &Value> = current
        .get("simlockDeviceHosts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|host| Some((str_at(host, "id")?, host)))
        .collect();
    for host in next
        .get_mut("simlockDeviceHosts")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let previous = str_at(host, "id").and_then(|id| hosts.get(id)).copied();
        rebind(host, previous, "agentToken", "gatewayUrl");
    }
}

/// `withoutRemovedSecretProviderReferences`: what referred to a removed secret
/// provider is unset.
fn drop_removed_providers(current: &Value, next: &mut Value) {
    let kept = object(next, "secretProviders");
    let removed: HashSet<String> = object(current, "secretProviders")
        .into_iter()
        .flatten()
        .filter(|(id, _)| !kept.is_some_and(|kept| kept.contains_key(*id)))
        .map(|(id, _)| id.clone())
        .collect();
    if removed.is_empty() {
        return;
    }
    let is_removed = |value: &Value| {
        is_secret_reference(value)
            && str_at(value, "provider").is_some_and(|id| removed.contains(id))
    };
    map_secret_values(next, &mut |value, _| {
        if is_removed(value) {
            json!("")
        } else {
            value.clone()
        }
    });
    for instance in object_mut(next, "providerInstances")
        .into_iter()
        .flat_map(Object::values_mut)
    {
        if let Some(environment) = instance
            .get_mut("environment")
            .and_then(Value::as_array_mut)
        {
            environment.retain(|variable| !variable.get("value").is_some_and(is_removed));
        }
    }
}

/// One secret file to write or remove.
#[derive(Debug)]
struct SecretChange {
    name: String,
    /// `None` removes the file.
    value: Option<String>,
    /// The secret whose value this one takes over, in place of `value`.
    copy_from: Option<String>,
    operation: &'static str,
    provider_instance_id: Option<String>,
    environment_variable: Option<String>,
}

impl SecretChange {
    fn new(slot: &SecretSlot, value: Option<String>, operation: &'static str) -> Self {
        Self {
            name: slot.secret_name.clone(),
            value,
            copy_from: None,
            operation,
            provider_instance_id: slot.provider_instance_id.clone(),
            environment_variable: slot.environment_variable.clone(),
        }
    }

    fn write(slot: &SecretSlot, value: String) -> Self {
        Self::new(slot, Some(value), "write-secret")
    }

    fn remove(slot: &SecretSlot, operation: &'static str) -> Self {
        Self::new(slot, None, operation)
    }

    fn mcp(change: mcp::Change) -> Self {
        let (name, value, copy_from, operation) = match change {
            mcp::Change::Write { name, value } => (name, Some(value), None, "write-secret"),
            mcp::Change::Copy { name, from } => (name, None, Some(from), "write-secret"),
            mcp::Change::Remove { name } => (name, None, None, "remove-secret"),
        };
        Self {
            name,
            value,
            copy_from,
            operation,
            provider_instance_id: None,
            environment_variable: None,
        }
    }

    fn failed(&self, operation: &'static str, path: &Path) -> ServerSettingsError {
        ServerSettingsError::new(operation, path).of(
            self.provider_instance_id.clone(),
            self.environment_variable.clone(),
        )
    }
}

/// `persistSettingsSecrets`: the settings as they are stored, and what that
/// does to the secret files.
fn plan_secrets(current: &Value, mut next: Value) -> (Value, Vec<SecretChange>) {
    // Only sensitive rows own a stored secret.
    let mut previous = Vec::new();
    let mut inline = HashMap::new();
    map_secrets(&mut current.clone(), &mut |slot| {
        if slot.sensitive {
            if !slot.redacted && !slot.value.is_empty() {
                inline.insert(slot.secret_name.clone(), slot.value.clone());
            }
            previous.push(SecretChange::remove(&slot, "remove-stale-secret"));
        }
        keep(slot)
    });

    let mut changes = Vec::new();
    let mut stored = HashSet::new();
    let mut kept = HashSet::new();
    let mut written = HashSet::new();
    let mut moved: Vec<SecretChange> = Vec::new();
    keep_references(current, &mut next);
    map_secrets(&mut next, &mut |slot| {
        let empty = |redacted| Mapped {
            value: String::new(),
            redacted,
        };
        if !slot.sensitive {
            changes.push(SecretChange::remove(&slot, "remove-secret"));
            return Mapped {
                value: slot.value,
                redacted: false,
            };
        }
        if slot.redacted {
            kept.insert(slot.secret_name.clone());
            stored.insert(slot.secret_name.clone());
            if let Some(value) = inline.get(&slot.secret_name) {
                moved.retain(|change| change.name != slot.secret_name);
                moved.push(SecretChange::write(&slot, value.clone()));
            }
            return empty(true);
        }
        if slot.value.is_empty() {
            changes.push(SecretChange::remove(&slot, "remove-secret"));
            return empty(false);
        }
        stored.insert(slot.secret_name.clone());
        written.insert(slot.secret_name.clone());
        changes.push(SecretChange::write(&slot, slot.value.clone()));
        empty(true)
    });
    // A value written into the file moves to the store only when nothing in
    // this save replaces it.
    changes.extend(
        moved
            .into_iter()
            .filter(|change| !written.contains(&change.name)),
    );
    for stale in previous {
        if !stored.contains(&stale.name) && !changes.iter().any(|c| c.name == stale.name) {
            changes.push(stale);
        }
    }
    // A redacted row still claims its stored secret.
    changes.retain(|change| change.value.is_some() || !kept.contains(&change.name));
    (next, changes)
}

/// What the secret files held before.
struct Applied<'a> {
    secrets: &'a SecretFiles,
    previous: Vec<(String, Option<Vec<u8>>)>,
}

impl Applied<'_> {
    fn roll_back(&self) {
        for (name, value) in self.previous.iter().rev() {
            let restored = match value {
                Some(value) => self.secrets.set(name, value),
                None => self.secrets.remove(name),
            };
            if let Err(error) = restored {
                tracing::warn!(%error, "failed to roll back settings secret");
            }
        }
    }
}

fn apply_secrets<'a>(
    secrets: &'a SecretFiles,
    changes: &[SecretChange],
    path: &Path,
) -> Result<Applied<'a>, ServerSettingsError> {
    let mut applied = Applied {
        secrets,
        previous: Vec::new(),
    };
    // Every copy reads its source before anything is written or removed, so a
    // rename that swaps two names, or drops the old one, moves both values.
    let mut copied = HashMap::new();
    for change in changes {
        if let Some(from) = &change.copy_from {
            let value = secrets
                .get(from)
                .map_err(|error| change.failed("read-secret", path).because("Error", error))?;
            copied.insert(change.name.clone(), value);
        }
    }
    for change in changes {
        // With nothing to copy, the target is removed: its value belongs to
        // the replaced configuration.
        let value = match &change.copy_from {
            Some(_) => copied.get(&change.name).cloned().flatten(),
            None => change
                .value
                .as_ref()
                .map(|value| value.clone().into_bytes()),
        };
        let result = secrets
            .get(&change.name)
            .map_err(|error| change.failed("read-secret", path).because("Error", error))
            .and_then(|previous| {
                // A failed write may still have changed the file.
                applied.previous.push((change.name.clone(), previous));
                let (done, operation) = match &value {
                    Some(value) => (secrets.set(&change.name, value), change.operation),
                    None if change.copy_from.is_some() => {
                        (secrets.remove(&change.name), "remove-secret")
                    }
                    None => (secrets.remove(&change.name), change.operation),
                };
                done.map_err(|error| change.failed(operation, path).because("Error", error))
            });
        if let Err(error) = result {
            applied.roll_back();
            return Err(error);
        }
    }
    Ok(applied)
}

fn normalized(settings: &Value) -> Result<Value, ServerSettingsError> {
    normalize(settings).map_err(|error| {
        ServerSettingsError::new("normalize", Path::new("<memory>")).because("SchemaError", error)
    })
}

/// Settings as they were stored.
pub(crate) struct Persisted {
    /// As the file holds them.
    pub settings: Value,
    /// With the secrets filled in.
    pub materialized: Value,
}

/// Stores `updated`, which an edit made of `current`. When it fails, the file
/// and the secret files stay as they were.
pub(crate) fn persist(
    path: &Path,
    secrets: &SecretFiles,
    current: &Value,
    mut updated: Value,
) -> Result<Persisted, ServerSettingsError> {
    // A client's echo of a redacted form first, then what it may not move.
    keep_references(current, &mut updated);
    keep_urls(current, &mut updated);
    drop_redirected(current, &mut updated);
    let mut updated = normalized(&updated)?;
    drop_removed_providers(current, &mut updated);
    let (mut planned, mut changes) = plan_secrets(current, updated);
    // MCP server values have secret names of their own, which follow a rename.
    let servers = mcp::plan(current, &mut planned);
    changes.extend(servers.into_iter().map(SecretChange::mcp));
    let next = normalized(&planned)?;

    let applied = apply_secrets(secrets, &changes, path)?;
    let written = materialize(&next, secrets)
        .map_err(|error| ServerSettingsError::new("read-secret", path).because("Error", error))
        .and_then(|materialized| {
            file::write(path, &next).map_err(|error| {
                ServerSettingsError::new("write-file", path).because("Error", error)
            })?;
            Ok(materialized)
        });
    match written {
        Ok(materialized) => Ok(Persisted {
            settings: next,
            materialized,
        }),
        Err(error) => {
            applied.roll_back();
            Err(error)
        }
    }
}
