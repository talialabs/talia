//! A variable that is read from a secret provider instead of typed: what the web app's
//! `SecretSourceInput` offers, takes and checks. The settings hold which provider and which path;
//! the secret itself is read by the server and never comes here.

use serde_json::{Map, Value, json};

use super::EnvField;
use crate::client::Call;
use crate::secrets_page;

const CHECK: &str = "server.checkSecretSource";
/// The longest path, in the UTF-16 units the web app counts.
const PATH_MAX: usize = 1024;

/// Where a secret is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// The id of a secret provider.
    pub provider: String,
    pub reference: String,
}

impl Reference {
    /// The setting that reads from here.
    #[must_use]
    pub fn value(&self) -> Value {
        json!({ "provider": self.provider, "reference": self.reference })
    }

    /// The variable of an entry that reads from here.
    pub(super) fn variable(&self, name: &str) -> Value {
        json!({ "name": name, "value": "", "secret": self.value(), "sensitive": true })
    }

    pub(crate) fn read(secret: &Value) -> Self {
        let text = |key: &str| secret[key].as_str().unwrap_or_default().to_owned();
        Self {
            provider: text("provider"),
            reference: text("reference"),
        }
    }
}

/// A provider a variable can be read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub label: String,
}

/// The providers that can be picked (`useSecretSources`): none when the server does not read
/// references, and none this app does not know.
#[must_use]
pub fn sources(config: &Value) -> Vec<Source> {
    if !secrets_page::offered(config) || config["secretReferences"] != true {
        return Vec::new();
    }
    secrets_page::providers(&config["settings"])
        .into_iter()
        .filter(|one| one.account.is_some())
        .map(|one| Source {
            id: one.id,
            label: one.label,
        })
        .collect()
}

/// What an empty field of a path shows. `known` when the provider is one of [`sources`].
#[must_use]
pub fn placeholder(known: bool) -> &'static str {
    if known { "op://vault/item/field" } else { "" }
}

/// What is said of a path that [`parse`] does not take.
#[must_use]
pub fn invalid_words(known: bool) -> &'static str {
    if known {
        "Use a 1Password reference like op://vault/item/field."
    } else {
        "Enter a valid secret reference."
    }
}

/// The reference a typed path makes, when it is one. `known` when the provider is one of
/// [`sources`]: all of those are 1Password's, whose paths have a form.
#[must_use]
pub fn parse(known: bool, provider: &str, typed: &str) -> Option<Reference> {
    let path = typed.trim();
    let sound = !path.is_empty()
        && path.encode_utf16().count() <= PATH_MAX
        && !path.contains(['\r', '\n'])
        && (!known || is_one_password(path));
    sound.then(|| Reference {
        provider: provider.to_owned(),
        reference: path.to_owned(),
    })
}

/// `op://vault/item/field` or `op://vault/item/section/field`, with at most one `?key=value`.
fn is_one_password(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("op://") else {
        return false;
    };
    let (names, query) = match rest.split_once('?') {
        Some((names, query)) => (names, Some(query)),
        None => (rest, None),
    };
    let word = |text: &str, also: fn(char) -> bool| !text.is_empty() && text.chars().all(also);
    let asked = query.is_none_or(|query| {
        query.split_once('=').is_some_and(|(key, value)| {
            word(key, |one| one.is_ascii_lowercase() || one == '-')
                && word(value, |one| {
                    one.is_ascii_alphanumeric() || "_-".contains(one)
                })
        })
    });
    let name = |name: &str| {
        word(name, |one| {
            one.is_ascii_alphanumeric() || " ._-".contains(one)
        }) && !name.starts_with(' ')
            && !name.ends_with(' ')
    };
    let parts = names.split('/').count();
    asked && (3..=4).contains(&parts) && names.split('/').all(name)
}

/// Puts a variable a driver asks for as read from a provider
/// (`nextProviderEnvironmentWithFieldSecret`); none takes the variable away.
pub fn set_reference(entry: &mut Map<String, Value>, field: &EnvField, from: Option<&Reference>) {
    let mut all = match entry.remove("environment") {
        Some(Value::Array(all)) => all,
        _ => Vec::new(),
    };
    all.retain(|one| one["name"] != field.name);
    all.extend(from.map(|from| from.variable(field.name)));
    if !all.is_empty() {
        entry.insert("environment".to_owned(), all.into());
    }
}

/// The reference a field of a driver's configuration holds, when it is read from a provider.
#[must_use]
pub fn config_reference(entry: &Map<String, Value>, key: &str) -> Option<Reference> {
    let held = entry.get("config")?.get(key)?;
    held.get("provider").map(|_| Reference::read(held))
}

/// Puts a field of a driver's configuration as read from a provider; none takes the field away.
pub fn set_config_reference(entry: &mut Map<String, Value>, key: &str, from: Option<&Reference>) {
    let mut config = match entry.remove("config") {
        Some(Value::Object(config)) => config,
        _ => Map::new(),
    };
    match from {
        Some(from) => config.insert(key.to_owned(), from.value()),
        None => config.remove(key),
    };
    if !config.is_empty() {
        entry.insert("config".to_owned(), config.into());
    }
}

/// Whether the session may ask if a reference resolves (`settings:write` and `providers:manage`,
/// as `sessionGrantsScope` reads a session).
#[must_use]
pub fn may_check(session: &Value) -> bool {
    let holds = |key: &str, scope: &str| {
        let list = session[key].as_array();
        list.is_some_and(|list| list.iter().any(|one| one == scope))
    };
    let granted = |scope: &str| {
        if session["permissions"].is_array() {
            return holds("permissions", scope);
        }
        // An older server has one scope for both.
        holds("scopes", scope)
            || (session["auth"]["serverUpdateScope"].is_null()
                && holds("scopes", "orchestration:operate"))
    };
    session["authenticated"] == true && granted("settings:write") && granted("providers:manage")
}

/// Why the check is off for a session that may not.
pub const CANNOT_CHECK: &str = "You cannot check secrets on this environment";

/// Whether the server can be asked if a reference resolves.
#[must_use]
pub fn can_check(config: &Value) -> bool {
    config["environment"]["capabilities"]["secretSourceCheck"] == true
}

#[must_use]
pub fn check(reference: &Reference) -> Call {
    Call::read(CHECK, json!({ "source": reference.value() }))
}

/// The server's words for why it does not resolve; none when it does.
#[must_use]
pub fn failure(answer: &Value) -> Option<String> {
    (answer["_tag"] != "Resolved").then(|| answer["detail"].as_str().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Value {
        json!({
            "featureFlags": { "secretProviders": true },
            "secretReferences": true,
            "settings": { "secretProviders": {
                "work": { "kind": "one_password", "label": "Work", "config": { "account": "acme" } },
                "odd": { "kind": "vault", "label": "Odd", "config": {} },
            } },
        })
    }

    #[test]
    fn the_providers_this_app_knows_can_be_picked_where_the_server_reads_them() {
        let sources_of = |config: &Value| {
            let all = sources(config);
            all.into_iter().map(|one| one.label).collect::<Vec<_>>()
        };
        assert_eq!(sources_of(&config()), ["Work"]);
        for key in ["featureFlags", "secretReferences"] {
            let mut without = config();
            without[key] = Value::Null;
            assert_eq!(sources(&without), []);
        }
    }

    /// The cases are those of the pattern of `secret-provider-onepassword` at 6deba9acf3.
    #[test]
    fn a_path_is_taken_as_1password_writes_them() {
        for good in [
            "op://vault/item/field",
            "  op://vault/item/field\n",
            "op://My Vault/item.v2/section/field_1",
            "op://vault/item/field?attribute=otp",
            "op://v/i/f?ssh-format=openssh",
        ] {
            let read = parse(true, "work", good).unwrap();
            assert_eq!(read.reference, good.trim());
        }
        for bad in [
            "",
            "   ",
            "op://vault/item",
            "op://a/b/c/d/e",
            "op://vault//field",
            "op://vault /item/field",
            "op://vault/item/field?",
            "op://vault/item/field?Attribute=otp",
            "op://vault/item/field?a=b?c=d",
            "op://vault/item/{{field}}",
            "vault/item/field",
        ] {
            assert_eq!(parse(true, "work", bad), None, "{bad}");
        }
        assert!(parse(false, "gone", "anything at all").is_some());
        assert_eq!(parse(false, "gone", "two\nlines"), None);
        let long = format!("op://v/i/{}", "f".repeat(PATH_MAX));
        assert_eq!(parse(true, "work", &long), None);
    }

    #[test]
    fn a_field_of_the_configuration_reads_from_a_provider_and_stops() {
        let from = parse(true, "work", "op://vault/item/field").unwrap();
        let mut entry = json!({"driver": "opencode", "config": {"serverUrl": "http://a"}});
        let entry = entry.as_object_mut().unwrap();
        set_config_reference(entry, "serverPassword", Some(&from));
        assert_eq!(config_reference(entry, "serverPassword"), Some(from));
        assert_eq!(config_reference(entry, "serverUrl"), None);
        set_config_reference(entry, "serverPassword", None);
        assert_eq!(entry["config"], json!({"serverUrl": "http://a"}));
    }

    #[test]
    fn a_session_that_lacks_a_scope_may_not_check() {
        let both = ["settings:write", "providers:manage"];
        assert!(may_check(
            &json!({"authenticated": true, "permissions": both})
        ));
        assert!(!may_check(
            &json!({"authenticated": true, "permissions": [both[0]]})
        ));
        assert!(!may_check(
            &json!({"authenticated": false, "permissions": both})
        ));
        let old = json!({"authenticated": true, "scopes": ["orchestration:operate"]});
        assert!(may_check(&old));
    }

    #[test]
    fn a_variable_a_driver_asks_for_reads_from_a_provider_and_stops() {
        let field = EnvField {
            name: "KEY",
            label: "Key",
            about: "",
            placeholder: "",
        };
        let mut entry = json!({ "environment": [
            { "name": "KEY", "value": "", "sensitive": true, "valueRedacted": true },
            { "name": "OTHER", "value": "1", "sensitive": false },
        ] })
        .as_object()
        .cloned()
        .unwrap();
        let from = parse(true, "work", "op://v/i/f").unwrap();
        set_reference(&mut entry, &field, Some(&from));
        assert_eq!(
            entry["environment"],
            json!([
                { "name": "OTHER", "value": "1", "sensitive": false },
                { "name": "KEY", "value": "", "sensitive": true,
                  "secret": { "provider": "work", "reference": "op://v/i/f" } },
            ])
        );
        assert_eq!(
            super::super::variable(&entry, "KEY").unwrap().from,
            Some(from)
        );
        set_reference(&mut entry, &field, None);
        assert_eq!(super::super::variables(&entry, &[]).len(), 1);
    }

    #[test]
    fn a_check_says_why_a_path_does_not_resolve() {
        assert_eq!(failure(&json!({ "_tag": "Resolved" })), None);
        let failed = json!({ "_tag": "Failed", "detail": "No such item." });
        assert_eq!(failure(&failed).unwrap(), "No such item.");
    }
}
