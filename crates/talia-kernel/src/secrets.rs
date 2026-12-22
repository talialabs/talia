//! Secrets that a setting names in a secret provider, such as 1Password,
//! instead of holding them (`secretReference.ts`,
//! `secrets/settingsSecretValue.ts`). `talia-secrets` reads them; whoever needs
//! one asks here and gets a [`Secret`], which does not show itself.
//!
//! A secret read here goes to the one who uses it and nowhere else: not into an
//! error, a log line, the settings file or the database.

use async_trait::async_trait;
use serde::Deserialize as _;
use serde_json::{Map, Value, json};
use talia_contracts::SecretReference;
use talia_provider::Secret;

/// Reads secrets through the configured secret providers (`SecretResolver`).
/// Always `wants`: without it no reference can be read.
#[async_trait]
pub trait SecretReader: Send + Sync {
    /// Values in input order; `None` marks a reference that could not be read.
    /// What was read before, a failed read too, is held for the server's life,
    /// so that nobody is asked to unlock twice. `fresh` asks the provider again
    /// and returns what it answered, but an unreadable or empty answer does not
    /// replace a value that is already held.
    async fn read(&self, references: &[SecretReference], fresh: bool) -> Vec<Option<Secret>>;

    /// Forgets the given references, or every one, so that the next read asks
    /// the provider again.
    async fn invalidate(&self, references: Option<&[SecretReference]>);

    /// Whether [`SecretReader::read`] without `fresh` would answer these at
    /// once, asking no provider and so waiting for no unlock.
    fn holds(&self, _references: &[SecretReference]) -> bool {
        true
    }

    /// The name the user gave a secret provider, or its id when it has none or
    /// is gone.
    fn label(&self, provider: &str) -> String;
}

/// `SettingsSecretUnresolvedError`: a secret a setting names could not be
/// read. It never passes for a missing one, so that nobody who would fall back
/// to another credential switches accounts in silence.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "Could not read the credential from the secret provider \"{provider}\". Unlock or fix it in Settings, then try again."
)]
pub struct SecretUnresolved {
    pub provider: String,
}

/// `isSecretReference`: the reference `value` is, if it names a secret.
pub fn secret_reference(value: &Value) -> Option<SecretReference> {
    value.is_object().then_some(())?;
    SecretReference::deserialize(value).ok()
}

/// The name of the provider of `reference`.
pub fn secret_label(reader: Option<&dyn SecretReader>, reference: &SecretReference) -> String {
    match reader {
        Some(reader) => reader.label(reference.provider.as_ref()),
        None => reference.provider.as_ref().to_owned(),
    }
}

/// The secrets of `references`, one read for all of them. One that is empty
/// reads as unreadable.
async fn read_all(
    reader: Option<&dyn SecretReader>,
    references: &[SecretReference],
) -> Vec<Option<Secret>> {
    let mut values = match reader {
        Some(reader) if !references.is_empty() => reader.read(references, false).await,
        _ => Vec::new(),
    };
    values.resize(references.len(), None);
    for value in &mut values {
        if value
            .as_ref()
            .is_some_and(|secret| talia_prims::js::trim(secret.reveal()).is_empty())
        {
            *value = None;
        }
    }
    values
}

/// The secret `reference` names.
///
/// # Errors
///
/// When it cannot be read, or is empty.
pub async fn read_secret(
    reader: Option<&dyn SecretReader>,
    reference: &SecretReference,
) -> Result<Secret, SecretUnresolved> {
    let read = read_all(reader, std::slice::from_ref(reference)).await;
    read.into_iter()
        .flatten()
        .next()
        .ok_or_else(|| SecretUnresolved {
            provider: secret_label(reader, reference),
        })
}

/// `requireSettingsSecret`: the literal a credential setting holds, or the
/// secret it names.
///
/// # Errors
///
/// As [`read_secret`], and for a value that is neither: it never passes for an
/// empty credential.
pub async fn require_secret(
    reader: Option<&dyn SecretReader>,
    value: &Value,
) -> Result<Secret, SecretUnresolved> {
    if let Some(literal) = value.as_str() {
        return Ok(Secret::new(literal));
    }
    match secret_reference(value) {
        Some(reference) => read_secret(reader, &reference).await,
        None => Err(SecretUnresolved {
            provider: value["provider"].as_str().unwrap_or_default().to_owned(),
        }),
    }
}

/// The fields of a driver's config that may name a secret
/// (`SettingsSecretValue` in its settings schema).
fn config_fields(driver: &str) -> &'static [&'static str] {
    match driver {
        "antigravity" => &["apiKey"],
        "opencode" => &["serverPassword"],
        _ => &[],
    }
}

/// Decoded settings and payloads hold a variable's reference as its value; the
/// contract's types hold it as the wire does, under `secret` beside an empty
/// `value`. Writes one provider instance's variables that way.
pub fn encode_variable_secrets(instance: &mut Value) {
    let variables = instance
        .get_mut("environment")
        .and_then(Value::as_array_mut);
    let variables = variables.into_iter().flatten();
    for variable in variables.filter_map(Value::as_object_mut) {
        if variable
            .get("value")
            .is_some_and(|value| !value.is_string())
            && let Some(reference) = variable.insert("value".to_owned(), json!(""))
        {
            variable.insert("secret".to_owned(), reference);
        }
    }
}

/// [`encode_variable_secrets`] over the payload of `server.updateSettings`,
/// which the server hands to a method decoded.
pub fn encode_update_secrets(payload: &mut Value) {
    let patched = payload.pointer_mut("/patch/providerInstances");
    let patched = patched.and_then(Value::as_object_mut);
    for instance in patched.into_iter().flat_map(Map::values_mut) {
        encode_variable_secrets(instance);
    }
    if let Some(instance) = payload.pointer_mut("/providerInstanceMutation/instance") {
        encode_variable_secrets(instance);
    }
}

/// The references a provider instance's settings entry holds, those of its
/// environment first, in the form the settings file keeps them.
pub fn instance_references(entry: &Value) -> Vec<SecretReference> {
    let environment = entry["environment"].as_array().into_iter().flatten();
    let driver = entry["driver"].as_str().unwrap_or_default();
    let fields = config_fields(driver).iter();
    environment
        .filter_map(|variable| secret_reference(&variable["secret"]))
        .chain(fields.filter_map(|field| secret_reference(&entry["config"][*field])))
        .collect()
}

/// `readInstanceSecrets`: puts each secret where a provider instance's settings
/// entry names it, as a driver reads the entry. Returns the names of those that
/// could not be read, and leaves them out.
pub async fn resolve_instance(reader: Option<&dyn SecretReader>, entry: &mut Value) -> Vec<String> {
    let references = instance_references(entry);
    if references.is_empty() {
        return Vec::new();
    }
    let values = read_all(reader, &references).await;
    place_secrets(entry, values)
}

/// `carryCheckedSecret`: puts `value` where `named`, an entry as the settings
/// keep it, has `reference`, in `read`, the same entry with its secrets in.
pub fn carry_secret(
    named: &Value,
    read: &mut Value,
    reference: &SecretReference,
    value: &Secret,
) {
    let is = |held: &Value| secret_reference(held).as_ref() == Some(reference);
    // An entry that was read whole has its variables in the same places.
    let variables = named["environment"].as_array().into_iter().flatten();
    for (index, variable) in variables.enumerate() {
        if is(&variable["secret"])
            && let Some(placed) = read["environment"].get_mut(index)
        {
            placed["value"] = json!(value.reveal());
        }
    }
    let driver = named["driver"].as_str().unwrap_or_default();
    for field in config_fields(driver) {
        if is(&named["config"][*field]) {
            read["config"][*field] = json!(value.reveal());
        }
    }
}

/// Takes every reference out of the entry of an instance that is off, which
/// asks nobody.
pub fn drop_instance_secrets(entry: &mut Value) {
    let named = instance_references(entry).len();
    place_secrets(entry, vec![None; named]);
}

/// Puts `values`, in the order of [`instance_references`], where the entry names
/// them.
fn place_secrets(entry: &mut Value, values: Vec<Option<Secret>>) -> Vec<String> {
    let mut values = values.into_iter();
    let mut unreadable = Vec::new();
    if let Some(environment) = entry.get_mut("environment").and_then(Value::as_array_mut) {
        environment.retain_mut(|variable| {
            if secret_reference(&variable["secret"]).is_none() {
                return true;
            }
            let Some(value) = values.next().flatten() else {
                unreadable.push(variable["name"].as_str().unwrap_or_default().to_owned());
                return false;
            };
            if let Some(variable) = variable.as_object_mut() {
                variable.remove("secret");
                variable.insert("value".to_owned(), json!(value.reveal()));
                variable.insert("sensitive".to_owned(), Value::Bool(true));
            }
            true
        });
    }
    let driver = entry["driver"].as_str().unwrap_or_default().to_owned();
    for field in config_fields(&driver) {
        if secret_reference(&entry["config"][*field]).is_none() {
            continue;
        }
        let value = values.next().flatten();
        if value.is_none() {
            unreadable.push((*field).to_owned());
        }
        // A driver reads a field that names nothing as one that holds nothing.
        entry["config"][*field] = json!(value.as_ref().map_or("", Secret::reveal));
    }
    unreadable
}

/// What an instance says whose secrets cannot all be read.
pub fn unreadable_instance(names: &[String]) -> String {
    format!(
        "Could not read {} from its secret provider. Unlock it, then refresh.",
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake(Mutex<Vec<Vec<String>>>);

    #[async_trait]
    impl SecretReader for Fake {
        async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
            let named: Vec<String> = references
                .iter()
                .map(|reference| reference.reference.as_ref().to_owned())
                .collect();
            let values = named
                .iter()
                .map(|name| match name.as_str() {
                    "gone" => None,
                    "blank" => Some(Secret::new(" \n")),
                    name => Some(Secret::new(format!("value of {name}\n"))),
                })
                .collect();
            self.0.lock().unwrap().push(named);
            values
        }

        async fn invalidate(&self, _: Option<&[SecretReference]>) {}

        fn label(&self, provider: &str) -> String {
            format!("label of {provider}")
        }
    }

    fn named(reference: &str) -> Value {
        json!({ "provider": "vault", "reference": reference })
    }

    fn entry() -> Value {
        json!({
            "driver": "opencode",
            "environment": [
                { "name": "PLAIN", "value": "kept", "sensitive": false },
                { "name": "READ", "value": "", "sensitive": false, "secret": named("a") },
                { "name": "GONE", "value": "", "sensitive": true, "secret": named("gone") },
                { "name": "BLANK", "value": "", "sensitive": true, "secret": named("blank") },
            ],
            "config": { "serverPassword": named("b"), "serverUrl": "http://host" },
        })
    }

    #[tokio::test]
    async fn an_instance_gets_its_secrets_in_one_read() {
        let reader = Fake(Mutex::default());
        let mut entry = entry();
        let unreadable = resolve_instance(Some(&reader), &mut entry).await;
        assert_eq!(unreadable, ["GONE", "BLANK"]);
        assert_eq!(
            entry,
            json!({
                "driver": "opencode",
                "environment": [
                    { "name": "PLAIN", "value": "kept", "sensitive": false },
                    { "name": "READ", "value": "value of a\n", "sensitive": true },
                ],
                "config": { "serverPassword": "value of b\n", "serverUrl": "http://host" },
            })
        );
        assert_eq!(*reader.0.lock().unwrap(), [["a", "gone", "blank", "b"]]);
        assert_eq!(
            unreadable_instance(&unreadable),
            "Could not read GONE, BLANK from its secret provider. Unlock it, then refresh."
        );
    }

    #[test]
    fn an_instance_that_is_off_loses_its_references() {
        let mut entry = entry();
        drop_instance_secrets(&mut entry);
        assert_eq!(entry["environment"].as_array().unwrap().len(), 1);
        assert_eq!(entry["config"]["serverPassword"], "");
    }

    #[tokio::test]
    async fn a_setting_is_its_literal_or_the_secret_it_names() {
        let reader = Fake(Mutex::default());
        let reader: Option<&dyn SecretReader> = Some(&reader);
        let literal = require_secret(reader, &json!("typed")).await.unwrap();
        assert_eq!(literal.reveal(), "typed");
        let read = require_secret(reader, &named("a")).await.unwrap();
        assert_eq!(read.reveal(), "value of a\n");
        let refused = require_secret(reader, &named("gone")).await.unwrap_err();
        assert_eq!(
            refused.to_string(),
            "Could not read the credential from the secret provider \"label of vault\". Unlock or fix it in Settings, then try again."
        );
        let without = require_secret(None, &named("a")).await.unwrap_err();
        assert_eq!(without.provider, "vault");
        let half = json!({"provider": "vault"});
        for neither in [half, json!(null), json!(1)] {
            assert!(require_secret(reader, &neither).await.is_err(), "{neither}");
        }
    }
}
