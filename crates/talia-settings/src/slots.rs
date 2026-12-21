//! Where settings hold secrets (`settingsSecrets.ts`), and the name each one
//! has in the secret store. Names stay stable across releases.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

use crate::schema;
use crate::value::{Object, bool_at, object_mut, set, str_at};

/// What a client sees in place of a saved secret.
pub const SECRET_REDACTED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// The fields of each driver's config that hold a secret.
pub(crate) fn provider_secret_fields(driver: &str) -> &'static [&'static str] {
    match driver {
        "antigravity" => &["apiKey"],
        "opencode" => &["serverPassword"],
        _ => &[],
    }
}

pub(crate) const USAGE_LIMIT_SECRET_FIELDS: [&str; 1] = ["managementKey"];
pub(crate) const TEXT_GENERATOR_SECRET_FIELDS: [&str; 1] = ["apiKey"];
pub(crate) const VOICE_SECRET_FIELDS: [&str; 4] = ["openai", "xai", "openrouter", "elevenlabs"];
pub(crate) const EAS_SECRET_FIELDS: [&str; 1] = ["accessToken"];
pub(crate) const SIMLOCK_SECRET_FIELDS: [&str; 1] = ["agentToken"];

pub(crate) fn host_secret_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "github" | "tanstack-source" => &["tokens", "signIns"],
        "gitcafe" => &["token"],
        "bitbucket" => &["accessToken", "apiToken"],
        _ => &[],
    }
}

pub(crate) fn encode(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(value.as_bytes())
}

/// `toLowerCase` after `trim`, as server hosts are keyed.
pub(crate) fn host_key(host: &str) -> String {
    host.trim().to_lowercase()
}

pub(crate) fn source_control_secret_name(kind: &str, field: &str, host: Option<&str>) -> String {
    let base = format!("source-control-{}-{}", encode(kind), encode(field));
    match host {
        None => base,
        Some(host) => format!("{base}-{}", encode(&host_key(host))),
    }
}

/// `isSecretReference`: the value names a secret of a secret provider.
pub(crate) fn is_secret_reference(value: &Value) -> bool {
    value.is_object() && schema::accepts("SecretReference", value)
}

/// One secret value in the settings.
#[derive(Clone, Debug)]
pub(crate) struct SecretSlot {
    pub secret_name: String,
    /// A provider environment variable, not a settings field.
    pub environment: bool,
    pub value: String,
    pub redacted: bool,
    pub sensitive: bool,
    #[expect(dead_code, reason = "names the variable in write errors")]
    pub provider_instance_id: Option<String>,
    #[expect(dead_code, reason = "names the variable in write errors")]
    pub environment_variable: Option<String>,
}

/// What a slot holds afterwards.
pub(crate) struct Mapped {
    pub value: String,
    pub redacted: bool,
}

/// `readSecretFieldValues`: the literal values a field holds, by server host.
pub(crate) fn read_field_values(value: &Value) -> Vec<(Option<String>, String)> {
    match value {
        Value::String(value) => vec![(None, value.clone())],
        Value::Object(entries) if !is_secret_reference(value) => entries
            .iter()
            .filter_map(|(host, entry)| Some((Some(host_key(host)), entry.as_str()?.to_owned())))
            .collect(),
        _ => Vec::new(),
    }
}

/// `writeSecretFieldValues`.
fn write_field_values(original: &Value, values: Vec<(Option<String>, String)>) -> Value {
    if original.is_string() {
        return json!(values.into_iter().next().map_or_else(String::new, |v| v.1));
    }
    if is_secret_reference(original) {
        return original.clone();
    }
    let mut next = Object::new();
    for (host, entry) in original.as_object().into_iter().flatten() {
        if is_secret_reference(entry) {
            next.insert(host_key(host), entry.clone());
        }
    }
    for (host, value) in values {
        next.insert(host.unwrap_or_default(), Value::String(value));
    }
    Value::Object(next)
}

fn map_fields(
    fields: &mut Object,
    secret_fields: &[&str],
    name: &SecretName<'_>,
    map: &mut dyn FnMut(SecretSlot) -> Mapped,
) {
    for field in secret_fields {
        let Some(original) = fields.get_mut(*field) else {
            continue;
        };
        if is_secret_reference(original) {
            continue;
        }
        let values = read_field_values(original)
            .into_iter()
            .map(|(host, value)| {
                let result = map(SecretSlot {
                    secret_name: name(field, host.as_deref()),
                    environment: false,
                    redacted: value == SECRET_REDACTED,
                    value,
                    sensitive: true,
                    provider_instance_id: None,
                    environment_variable: None,
                });
                let value = if result.redacted {
                    SECRET_REDACTED.to_owned()
                } else {
                    result.value
                };
                (host, value)
            })
            .collect();
        *original = write_field_values(original, values);
    }
}

fn map_environment(
    instance_id: &str,
    environment: &mut [Value],
    map: &mut dyn FnMut(SecretSlot) -> Mapped,
) {
    for variable in environment {
        let name = str_at(variable, "name").unwrap_or_default().to_owned();
        let redacted = bool_at(variable, "valueRedacted") == Some(true);
        let sensitive = bool_at(variable, "sensitive") == Some(true);
        crate::value::remove(variable, "valueRedacted");
        // A secret reference is not itself secret; storage sees the value cleared.
        let reference = variable.get("value").filter(|v| !v.is_string()).cloned();
        let result = map(SecretSlot {
            secret_name: format!("provider-env-{}-{}", encode(instance_id), encode(&name)),
            environment: true,
            value: str_at(variable, "value").unwrap_or_default().to_owned(),
            redacted: reference.is_none() && redacted,
            sensitive,
            provider_instance_id: Some(instance_id.to_owned()),
            environment_variable: Some(name),
        });
        if reference.is_some() {
            continue;
        }
        set(variable, "value", Value::String(result.value));
        if result.redacted {
            set(variable, "valueRedacted", Value::Bool(true));
        }
    }
}

/// The secret name of a field, or of one host's entry under it.
type SecretName<'a> = dyn Fn(&str, Option<&str>) -> String + 'a;

/// Fields of one settings object that may hold secrets, with the secret name
/// each would have.
type FieldGroup<'a> = dyn FnMut(&mut Object, &[&str], &SecretName<'_>) + 'a;

/// The environment variables of one provider instance.
type EnvironmentGroup<'a> = dyn FnMut(&str, &mut [Value]) + 'a;

/// `mapSecretFieldGroups`: every place settings hold secrets, in upstream's
/// order.
fn for_each_group(
    settings: &mut Value,
    fields_of: &mut FieldGroup<'_>,
    mut environment_of: Option<&mut EnvironmentGroup<'_>>,
    voice_of: &mut FieldGroup<'_>,
) {
    for (id, instance) in object_mut(settings, "providerInstances")
        .into_iter()
        .flatten()
    {
        let driver = str_at(instance, "driver").unwrap_or_default().to_owned();
        if let Some(config) = object_mut(instance, "config") {
            fields_of(config, provider_secret_fields(&driver), &|field, host| {
                let base = format!(
                    "provider-config-{}-{}-{}",
                    encode(id),
                    encode(&driver),
                    encode(field)
                );
                suffixed(base, host)
            });
        }
        if let Some(environment) = instance
            .get_mut("environment")
            .and_then(Value::as_array_mut)
            && let Some(environment_of) = environment_of.as_mut()
        {
            environment_of(id, environment);
        }
    }
    for (kind, fields) in object_mut(settings, "sourceControlHosts")
        .into_iter()
        .flatten()
    {
        if let Some(fields) = fields.as_object_mut() {
            fields_of(fields, host_secret_fields(kind), &|field, host| {
                source_control_secret_name(kind, field, host)
            });
        }
    }
    for (id, source) in object_mut(settings, "usageLimitSources")
        .into_iter()
        .flatten()
    {
        if let Some(fields) = source.as_object_mut() {
            fields_of(fields, &USAGE_LIMIT_SECRET_FIELDS, &|field, host| {
                let base = format!("usage-limit-source-{}", encode(id));
                match host {
                    None if field == "managementKey" => base,
                    None => format!("{base}-{}", encode(field)),
                    Some(host) => format!("{base}-{}-{}", encode(field), encode(host)),
                }
            });
        }
    }
    for (id, generator) in object_mut(settings, "textGenerators").into_iter().flatten() {
        if let Some(fields) = generator.as_object_mut() {
            fields_of(fields, &TEXT_GENERATOR_SECRET_FIELDS, &|field, host| {
                let base = format!("text-generator-{}-{}", encode(id), encode(field));
                suffixed(base, host)
            });
        }
    }
    // Its own prefix: an Expo and a Simlock host may share an id.
    for (list, prefix, secret_fields) in [
        ("easDeviceHosts", "device-host", &EAS_SECRET_FIELDS),
        (
            "simlockDeviceHosts",
            "simlock-device-host",
            &SIMLOCK_SECRET_FIELDS,
        ),
    ] {
        for host_entry in settings
            .get_mut(list)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let id = str_at(host_entry, "id").unwrap_or_default().to_owned();
            if let Some(fields) = host_entry.as_object_mut() {
                fields_of(fields, secret_fields, &|field, host| {
                    let base = format!("{prefix}-{}-{}", encode(&id), encode(field));
                    suffixed(base, host)
                });
            }
        }
    }
    if let Some(fields) = object_mut(settings, "cloudSpeechCredentials") {
        voice_of(fields, &VOICE_SECRET_FIELDS, &|provider, _| {
            format!("voice-cloud-{provider}")
        });
    }
}

fn suffixed(base: String, host: Option<&str>) -> String {
    match host {
        None => base,
        Some(host) => format!("{base}-{}", encode(host)),
    }
}

/// `mapSettingsSecrets`: every secret slot.
pub(crate) fn map_secrets(settings: &mut Value, map: &mut dyn FnMut(SecretSlot) -> Mapped) {
    // Two borrows of `map`, never at once.
    let map = std::cell::RefCell::new(map);
    let mut fields = |fields: &mut Object, secret_fields: &[&str], name: &SecretName<'_>| {
        map_fields(fields, secret_fields, name, &mut **map.borrow_mut());
    };
    let mut voice = |fields: &mut Object, secret_fields: &[&str], name: &SecretName<'_>| {
        map_fields(fields, secret_fields, name, &mut **map.borrow_mut());
    };
    let mut environment = |instance: &str, variables: &mut [Value]| {
        map_environment(instance, variables, &mut **map.borrow_mut());
    };
    for_each_group(settings, &mut fields, Some(&mut environment), &mut voice);
}

/// `mapSettingsSecretValues`: what each secret field holds, a literal or a
/// reference, with the secret name of its slot. Provider environment variables
/// are left as they are.
pub(crate) fn map_secret_values(settings: &mut Value, map: &mut dyn FnMut(&Value, &str) -> Value) {
    let map = std::cell::RefCell::new(map);
    let apply = |value: &mut Value, name: String| {
        if value.is_string() || is_secret_reference(value) {
            *value = (map.borrow_mut())(value, &name);
        }
    };
    let visit = |fields: &mut Object, secret_fields: &[&str], name: &SecretName<'_>| {
        for field in secret_fields {
            let Some(value) = fields.get_mut(*field) else {
                continue;
            };
            match value {
                Value::Object(_) if !is_secret_reference(value) => {
                    for (host, entry) in value.as_object_mut().into_iter().flatten() {
                        apply(entry, name(field, Some(&host_key(host))));
                    }
                }
                _ => apply(value, name(field, None)),
            }
        }
    };
    let mut fields = &visit;
    let mut voice = &visit;
    for_each_group(settings, &mut fields, None, &mut voice);
}
