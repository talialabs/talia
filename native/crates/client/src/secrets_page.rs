//! The secret providers of an environment (the web app's `SecretsSettings`,
//! `SecretProviderDialog` and their logic): accounts of a password manager that provider variables
//! read values from. The server reads the values itself, when an agent starts, so nothing here
//! ever holds one: a provider is a name and an account.

use serde_json::{Map, Value, json};

use crate::client::Call;
use crate::limits::driver_name;
use crate::providers::{Control, driver};
use crate::settings::UPDATE;

/// The one kind a server can load.
const KIND: &str = "one_password";
/// The longest a name and an account may be, in the UTF-16 units the web app's fields count.
const NAME_MAX: usize = 64;
const ACCOUNT_MAX: usize = 253;

/// Whether this server has the web app show the page at all.
#[must_use]
pub fn offered(config: &Value) -> bool {
    config["featureFlags"]["secretProviders"] == true
}

/// Whether this server can be told about secret providers.
#[must_use]
pub fn managed(config: &Value) -> bool {
    config["secretProviderSettings"] == true
}

/// A provider as the page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub label: String,
    pub kind: String,
    /// None for a kind, or a config, this app does not know: it can only be removed.
    pub account: Option<String>,
}

fn provider(id: &str, held: &Value) -> Provider {
    let kind = string(held, "kind");
    let account = held["config"]["account"]
        .as_str()
        .filter(|account| kind == KIND && is_account(account));
    Provider {
        id: id.to_owned(),
        label: string(held, "label").to_owned(),
        kind: kind.to_owned(),
        account: account.map(str::to_owned),
    }
}

/// The providers of the settings, in the order they are held.
#[must_use]
pub fn providers(settings: &Value) -> Vec<Provider> {
    entries(&settings["secretProviders"])
        .map(|(id, held)| provider(id, held))
        .collect()
}

/// What is in the two fields of the dialog.
#[derive(Clone, Copy, Debug)]
pub struct Draft<'a> {
    pub name: &'a str,
    pub account: &'a str,
}

/// What stops a save, a word under each field that is wrong.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Issues {
    pub name: Option<&'static str>,
    pub account: Option<&'static str>,
}

/// A provider that is ready to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub label: String,
    pub account: String,
}

/// The entry a draft adds, or replaces when `editing` names one.
///
/// # Errors
///
/// Every field that is wrong.
pub fn entry(draft: Draft, existing: &[Provider], editing: Option<&str>) -> Result<Entry, Issues> {
    let label = trim(draft.name);
    let account = trim(draft.account);
    let mut issues = Issues {
        name: match label {
            "" => Some("Enter a name."),
            label if length(label) > NAME_MAX => {
                Some("Expected a value with a length of at most 64")
            }
            _ => None,
        },
        account: match account {
            "" => Some("Enter the 1Password account."),
            account if length(account) > ACCOUNT_MAX => {
                Some("Expected a value with a length of at most 253")
            }
            account if !is_account(account) => Some(
                "1Password account must be a shorthand, sign-in address, or ID with no spaces.",
            ),
            _ => None,
        },
    };
    let id = match editing {
        Some(id) => id.to_owned(),
        None if issues.name.is_some() => String::new(),
        None => {
            let taken = |id: &str| existing.iter().any(|one| one.id == id);
            let id = slug(label).unwrap_or_else(|| free_id(taken));
            if taken(&id) {
                issues.name = Some("A secret provider with this name exists.");
            }
            id
        }
    };
    if issues != Issues::default() {
        return Err(issues);
    }
    Ok(Entry {
        id,
        label: label.to_owned(),
        account: account.to_owned(),
    })
}

/// The id a name gives; none for a name with no Latin letter or digit.
fn slug(name: &str) -> Option<String> {
    let mut slug = String::new();
    let mut gap = false;
    for letter in name.to_lowercase().chars() {
        if letter.is_ascii_lowercase() || letter.is_ascii_digit() {
            if gap && !slug.is_empty() {
                slug.push('-');
            }
            gap = false;
            slug.push(letter);
        } else {
            gap = true;
        }
    }
    slug.truncate(NAME_MAX);
    let slug = slug.trim_end_matches('-');
    (!slug.is_empty()).then(|| slug.to_owned())
}

fn free_id(taken: impl Fn(&str) -> bool) -> String {
    let mut id = "one-password".to_owned();
    let mut number = 1;
    while taken(&id) {
        number += 1;
        id = format!("one-password-{number}");
    }
    id
}

/// What `op --account` accepts, and nothing that could be read as an option.
fn is_account(account: &str) -> bool {
    length(account) <= ACCOUNT_MAX
        && account.starts_with(|c: char| c.is_ascii_alphanumeric())
        && account
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// JavaScript's `String.prototype.trim`.
fn trim(words: &str) -> &str {
    words.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

fn length(words: &str) -> usize {
    words.encode_utf16().count()
}

fn update(providers: Value) -> Call {
    Call::change(UPDATE, json!({ "patch": { "secretProviders": providers } })).private()
}

/// Adds the provider, or replaces the one of this id.
#[must_use]
pub fn save(entry: &Entry) -> Call {
    update(json!({ &entry.id: {
        "kind": KIND,
        "label": entry.label,
        "config": { "account": entry.account },
    } }))
}

/// Takes the provider out; the server unsets what read from it.
#[must_use]
pub fn remove(id: &str) -> Call {
    update(json!({ id: null }))
}

/// A forge's kind, its name, and its fields that can read from a provider with what each is called.
/// A field called nothing is a map with a token for each host.
type Forge = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const FORGES: [Forge; 4] = [
    ("github", "GitHub", &[("tokens", "")]),
    ("gitcafe", "GitCafe", &[("token", "Token")]),
    ("tanstack-source", "TanStack Source", &[("tokens", "")]),
    (
        "bitbucket",
        "Bitbucket",
        &[("accessToken", "Access token"), ("apiToken", "API token")],
    ),
];

const VOICES: [(&str, &str); 4] = [
    ("openai", "OpenAI"),
    ("xai", "Grok Voice Transcribe"),
    ("openrouter", "OpenRouter"),
    ("elevenlabs", "ElevenLabs"),
];

/// What reads from the provider `id`, a readable name for each field, in the order of the
/// settings. The server says where the references are only to a client that asks for them.
#[must_use]
pub fn uses(settings: &Value, id: &str) -> Vec<String> {
    let reads = |held: &Value| held["provider"] == id && held["reference"].is_string();
    let mut uses = Vec::new();
    let mut add = |owner: &str, what: &str| uses.push(format!("{owner} \u{b7} {what}"));

    for (instance_id, instance) in entries(&settings["providerInstances"]) {
        let kind = string(instance, "driver");
        let known = driver(kind);
        let owner = instance["displayName"].as_str().unwrap_or_else(|| {
            if known.is_some() || kind == "acpRegistry" {
                driver_name(kind)
            } else {
                instance_id
            }
        });
        for field in known.iter().flat_map(|known| known.fields) {
            if field.control == Control::Secret && reads(&instance["config"][field.key]) {
                add(owner, field.label);
            }
        }
        for variable in instance["environment"].as_array().into_iter().flatten() {
            // A variable that reads from a provider keeps the reference beside an empty value.
            if reads(&variable["secret"]) || reads(&variable["value"]) {
                add(owner, string(variable, "name"));
            }
        }
    }
    for (kind, owner, fields) in FORGES {
        let held = &settings["sourceControlHosts"][kind];
        for (field, label) in fields {
            if label.is_empty() {
                // A token for each host, named by the host.
                for (host, token) in entries(&held[field]) {
                    if reads(token) {
                        add(owner, host);
                    }
                }
            } else if reads(&held[field]) {
                add(owner, label);
            }
        }
    }
    for (list, address, field, label) in [
        (
            "usageLimitSources",
            "url",
            "managementKey",
            "Management Key",
        ),
        ("textGenerators", "baseUrl", "apiKey", "Api Key"),
    ] {
        for (_, held) in entries(&settings[list]) {
            if reads(&held[field]) {
                let owner = held["label"].as_str();
                add(owner.unwrap_or_else(|| string(held, address)), label);
            }
        }
    }
    for (list, field, label) in [
        ("easDeviceHosts", "accessToken", "Access Token"),
        ("simlockDeviceHosts", "agentToken", "Agent Token"),
    ] {
        for host in settings[list].as_array().into_iter().flatten() {
            if reads(&host[field]) {
                add(string(host, "label"), label);
            }
        }
    }
    for (key, name) in VOICES {
        if reads(&settings["cloudSpeechCredentials"][key]) {
            add("Voice", name);
        }
    }
    uses
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flat_map(Map::iter)
}

#[cfg(test)]
mod tests;
