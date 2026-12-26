//! `settings.json` for a second server on the same machine: without secrets,
//! and without what must not be done twice.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};

/// A saved secret as upstream writes it into the file (`SECRET_REDACTED`).
const REDACTED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// Fields that hold a secret, wherever they are (`settingsSecrets.ts`,
/// `mcpServerSecrets.ts`). A value that was typed into the file is there in
/// clear until a server has read it.
const SECRET_FIELDS: &[&str] = &[
    "apiKey",
    "serverPassword",
    "managementKey",
    "accessToken",
    "agentToken",
    "apiToken",
    "token",
    "tokens",
    "signIns",
    "clientSecret",
];
const SPEECH: &str = "cloudSpeechCredentials";
/// How a part of the name of a variable or a header ends that holds a secret.
/// Where nobody marked it as one, its value is in the file in clear.
const SECRET_NAMES: &[&str] = &[
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "CREDENTIAL",
    "CREDENTIALS",
    "AUTHORIZATION",
    "COOKIE",
];
/// How the keys begin that say themselves what they are, whatever holds them.
const SECRET_VALUES: &[&str] = &[
    "sk-",
    "sk_",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xai-",
    "gsk_",
    "hf_",
    "AIza",
    "AKIA",
    "eyJ",
    "Bearer ",
    "Basic ",
    "-----BEGIN",
];

/// Settings that go back to their default, and why.
const RESET: &[(&str, &str)] = &[
    (
        "storageCleanup",
        "would remove worktrees that both servers use",
    ),
    (
        "worktreeCleanup",
        "would remove worktrees that both servers use",
    ),
    (
        "worktreesDirectory",
        "talia makes its worktrees in its own folder",
    ),
    (
        "previousWorktreesDirectories",
        "belongs to the setting before",
    ),
    (
        "autoUpdateProviders",
        "the other server updates the agents already",
    ),
    ("workflowsEnabled", "workflows are not copied"),
    ("guestSharingEnabled", "guest links are not copied"),
    (
        "observability",
        "traces would mix with those of the other server",
    ),
];

/// "Automatically pull" of the source: the other server pulls these folders
/// already, so it is off in the copy.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Pull {
    /// For every project that does not say otherwise.
    pub by_default: bool,
    /// What a project says itself.
    own: BTreeMap<String, bool>,
    /// The projects' rows no longer count (`projectSettingsFolded`).
    folded: bool,
}

const PULL: &str = "defaultAutoPull";
const OLDER_PULL: &str = "projectAutoPullOverrides";

impl Pull {
    /// Takes it out of the settings, as upstream reads it
    /// (`foldLegacyProjectSettings`).
    fn take(settings: &mut Map<String, Value>) -> Self {
        let mut own = BTreeMap::new();
        let folded = settings.get("projectSettingsFolded") == Some(&Value::Bool(true));
        let older = settings.shift_remove(OLDER_PULL);
        if let Some(Value::Object(older)) = older.filter(|_| !folded) {
            let said = older.into_iter();
            own.extend(said.filter_map(|(project, pulls)| Some((project, pulls.as_bool()?))));
        }
        let projects = settings.get_mut("projectSettingsOverrides");
        for (project, of_project) in projects
            .and_then(Value::as_object_mut)
            .into_iter()
            .flatten()
        {
            let said = of_project
                .as_object_mut()
                .and_then(|of_project| of_project.shift_remove(PULL)?.as_bool());
            own.extend(said.map(|pulls| (project.clone(), pulls)));
        }
        Self {
            by_default: settings.shift_remove(PULL) == Some(Value::Bool(true)),
            own,
            folded,
        }
    }

    /// Whether the source pulls this project; `row` is what its row says.
    pub fn is_on(&self, project: &str, row: bool) -> bool {
        let own = self.own.get(project).copied();
        own.unwrap_or(self.by_default || (row && !self.folded))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub pull: Pull,
    /// Where a secret has to be entered again, as a path in the settings.
    pub secrets: Vec<String>,
    /// The setting and why it has its default now.
    pub reset: Vec<(String, &'static str)>,
}

/// What a person called an account, else its id. The first account of a driver
/// has the driver's id and may be called `first`.
pub(crate) fn name_of(id: &str, instance: &Value, driver: &str, first: &str) -> String {
    let name = instance.get("displayName").and_then(Value::as_str);
    let name = name.map(str::trim).filter(|name| !name.is_empty());
    name.unwrap_or(if id == driver { first } else { id })
        .to_owned()
}

/// The accounts of Codex whose login the app keeps itself ("add account"), not
/// `codex` in its own folder.
pub(crate) fn codex_accounts(settings: &Value) -> Vec<String> {
    let instances = settings.get("providerInstances").and_then(Value::as_object);
    { instances.into_iter().flatten() }
        .filter(|(_, instance)| {
            instance.get("driver").and_then(Value::as_str) == Some("codex")
                && instance
                    .pointer("/config/setupMode")
                    .and_then(Value::as_str)
                    == Some("managed")
        })
        .map(|(id, instance)| name_of(id, instance, "codex", "Codex"))
        .collect()
}

/// Changes the settings of the source into those of the copy.
pub(crate) fn separate(settings: &mut Value) -> Changes {
    let mut changes = Changes::default();
    let Some(settings) = settings.as_object_mut() else {
        return changes;
    };
    changes.pull = Pull::take(settings);
    reset(settings, "", &mut changes);
    if let Some(projects) = settings
        .get_mut("projectSettingsOverrides")
        .and_then(Value::as_object_mut)
    {
        for (project, own) in projects {
            if let Some(own) = own.as_object_mut() {
                reset(own, &format!("project {project}: "), &mut changes);
            }
        }
    }
    blank_within(settings, "", &mut changes);
    changes
}

fn reset(settings: &mut Map<String, Value>, place: &str, changes: &mut Changes) {
    for (key, why) in RESET {
        let Some(removed) = settings.shift_remove(*key) else {
            continue;
        };
        // What is off or empty needs no mention.
        let says_nothing = match &removed {
            Value::Null | Value::Bool(false) => true,
            Value::String(text) => text.is_empty(),
            Value::Array(list) => list.is_empty(),
            Value::Object(fields) => fields.is_empty(),
            _ => false,
        };
        if !says_nothing {
            changes.reset.push((format!("{place}{key}"), why));
        }
    }
}

/// It names a secret of a password manager and is none itself.
fn is_reference(value: &Value) -> bool {
    value.get("provider").is_some() && value.get("reference").is_some()
}

/// Whether a variable or a header holds a secret, marked as one or not. One that
/// only says where a secret is, as `GOOGLE_APPLICATION_CREDENTIALS` does, is none.
fn is_secret(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let mut parts = name.split(|c: char| !c.is_ascii_alphanumeric());
    let is_named = parts.any(|part| SECRET_NAMES.iter().any(|end| part.ends_with(end)));
    let is_one = is_named || SECRET_VALUES.iter().any(|it| value.starts_with(it));
    is_one && !(Path::new(value).is_absolute() && Path::new(value).exists())
}

fn join(place: &str, key: &str) -> String {
    if place.is_empty() {
        key.to_owned()
    } else {
        format!("{place}.{key}")
    }
}

fn blank_within(object: &mut Map<String, Value>, place: &str, changes: &mut Changes) {
    // A variable or header: `{name, value, sensitive, valueRedacted}`.
    let flagged = |key: &str| object.get(key).and_then(Value::as_bool) == Some(true);
    let text = |key: &str| object.get(key).and_then(Value::as_str);
    let unmarked = !flagged("sensitive")
        && matches!((text("name"), text("value")), (Some(name), Some(value)) if is_secret(name, value));
    let (sensitive, redacted) = (flagged("sensitive") || unmarked, flagged("valueRedacted"));
    if unmarked {
        // What is entered again is kept as a secret.
        object.insert("sensitive".to_owned(), Value::from(true));
    }
    if (sensitive || redacted) && object.get("value").is_none_or(Value::is_string) {
        let was = object.insert("value".to_owned(), Value::from(""));
        let had = redacted || was.is_some_and(|was| was != "");
        object.shift_remove("valueRedacted");
        object.shift_remove("storedAs");
        if had {
            changes.secrets.push(place.to_owned());
        }
    }
    for (key, value) in object {
        let at = join(place, key);
        if SECRET_FIELDS.contains(&key.as_str()) || place == SPEECH {
            blank_all(value, &at, changes);
        } else {
            visit(value, &at, changes);
        }
    }
}

fn visit(value: &mut Value, place: &str, changes: &mut Changes) {
    match value {
        Value::Object(object) => blank_within(object, place, changes),
        Value::Array(list) => {
            for (index, entry) in list.iter_mut().enumerate() {
                let name = ["name", "id"]
                    .iter()
                    .find_map(|key| entry.get(key)?.as_str());
                let name = name.map_or_else(|| index.to_string(), str::to_owned);
                visit(entry, &join(place, &name), changes);
            }
        }
        Value::String(text) if text == REDACTED => blank_all(value, place, changes),
        _ => {}
    }
}

/// Every text at or below a field that holds nothing but secrets.
fn blank_all(value: &mut Value, place: &str, changes: &mut Changes) {
    match value {
        Value::String(text) if !text.is_empty() => {
            text.clear();
            changes.secrets.push(place.to_owned());
        }
        Value::Object(_) if is_reference(value) => {}
        // One secret with its flags.
        Value::Object(object) if object.contains_key("valueRedacted") => {
            blank_within(object, place, changes);
        }
        // One for each host.
        Value::Object(entries) => {
            for (key, entry) in entries {
                blank_all(entry, &join(place, key), changes);
            }
        }
        Value::Array(entries) => {
            for (index, entry) in entries.iter_mut().enumerate() {
                blank_all(entry, &join(place, &index.to_string()), changes);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn secrets_go_and_are_named() {
        let mut settings = json!({
            "defaultRuntimeMode": "full-access",
            "providerInstances": {
                "claude_work": {
                    "driver": "claudeAgent",
                    "config": {"homePath": "/home/me/.claude-work"},
                    "environment": [
                        {"name": "API_KEY", "value": "", "sensitive": true, "valueRedacted": true},
                        {"name": "TYPED", "value": "typed-secret", "sensitive": true},
                        {"name": "EMPTY", "value": "", "sensitive": true},
                        {"name": "PLAIN", "value": "shown", "sensitive": false},
                        {"name": "VAULT", "sensitive": true,
                         "value": {"provider": "op", "reference": "op://a/b"}},
                    ],
                },
                "oc": {"driver": "opencode", "config": {"serverPassword": REDACTED}},
            },
            "sourceControlHosts": {
                "github": {"tokens": {"github.com": REDACTED, "ghe.local": "typed-secret"}},
                "bitbucket": {"accessToken": {"provider": "op", "reference": "op://a/c"}},
            },
            "cloudSpeechCredentials": {"openai": REDACTED, "xai": ""},
            "projectSettingsOverrides": {"project:1": {"mcpServers": {"tracker": {"transport": {
                "url": "https://mcp.example",
                "headers": [{"name": "Authorization", "value": "", "valueRedacted": true,
                             "sensitive": true}],
                "oauth": {"clientId": "id", "clientSecret":
                    {"value": "typed-secret", "sensitive": true}},
            }}}}},
        });
        let changes = separate(&mut settings);
        assert_eq!(
            changes.secrets,
            [
                "providerInstances.claude_work.environment.API_KEY",
                "providerInstances.claude_work.environment.TYPED",
                "providerInstances.oc.config.serverPassword",
                "sourceControlHosts.github.tokens.github.com",
                "sourceControlHosts.github.tokens.ghe.local",
                "cloudSpeechCredentials.openai",
                "projectSettingsOverrides.project:1.mcpServers.tracker.transport.headers.Authorization",
                "projectSettingsOverrides.project:1.mcpServers.tracker.transport.oauth.clientSecret.value",
            ]
        );
        let text = settings.to_string();
        assert!(!text.contains("typed-secret"), "{text}");
        assert!(
            !text.contains(REDACTED) && !text.contains("valueRedacted"),
            "{text}"
        );
        for kept in [
            "op://a/b",
            "op://a/c",
            "shown",
            "/home/me/.claude-work",
            "full-access",
        ] {
            assert!(text.contains(kept), "{kept} is gone from {text}");
        }
    }

    /// Nobody marked them, so they are in the file in clear.
    #[test]
    fn a_secret_that_nobody_marked_goes_too() {
        let file = std::env::current_exe().unwrap();
        let there = file.to_str().unwrap();
        let of = |name: &str, value: &str| json!({"name": name, "value": value});
        let marked = |name: &str| json!({"name": name, "value": "", "sensitive": true});
        let mut settings = json!({
            "providerInstances": {"work": {"driver": "codex", "environment": [
                {"name": "OPENAI_API_KEY", "value": "typed-secret", "sensitive": false},
                of("OPENAI_API_KEY_2", "typed-secret"),
                of("proxyPassword", "typed-secret"),
                of("PLAIN", "sk-typed-secret"),
                of("KEY_FILE", there),
                of("MAX_OUTPUT_TOKENS", "4096"),
                of("OPENAI_BASE_URL", "https://one.example"),
                of("EMPTY_TOKEN", ""),
            ]}},
            "mcpServers": {"tracker": {"transport": {
                "url": "https://mcp.example",
                "headers": [of("Authorization", "typed-secret"), of("X-Team", "shown")],
            }}},
        });
        let changes = separate(&mut settings);
        assert_eq!(
            changes.secrets,
            [
                "providerInstances.work.environment.OPENAI_API_KEY",
                "providerInstances.work.environment.OPENAI_API_KEY_2",
                "providerInstances.work.environment.proxyPassword",
                "providerInstances.work.environment.PLAIN",
                "mcpServers.tracker.transport.headers.Authorization",
            ]
        );
        let account = &settings["providerInstances"]["work"]["environment"];
        assert_eq!(
            *account,
            json!([
                marked("OPENAI_API_KEY"),
                marked("OPENAI_API_KEY_2"),
                marked("proxyPassword"),
                marked("PLAIN"),
                of("KEY_FILE", there),
                of("MAX_OUTPUT_TOKENS", "4096"),
                of("OPENAI_BASE_URL", "https://one.example"),
                marked("EMPTY_TOKEN"),
            ])
        );
        let headers = &settings["mcpServers"]["tracker"]["transport"]["headers"];
        assert_eq!(
            *headers,
            json!([marked("Authorization"), of("X-Team", "shown")])
        );
        // Neither does what names them have a value.
        assert!(!format!("{settings}{changes:?}").contains("typed-secret"));
    }

    #[test]
    fn what_both_would_do_is_off() {
        let mut settings = json!({
            "storageCleanup": {"worktreeOnMerge": true},
            "worktreesDirectory": "",
            "autoUpdateProviders": true,
            "sidebarAutoSettleAfterDays": 3,
            "projectSettingsOverrides": {
                "project:1": {"worktreeCleanup": {"mode": "custom"}, "branchNamePrefix": "me"},
            },
        });
        let changes = separate(&mut settings);
        let names: Vec<&str> = changes
            .reset
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "storageCleanup",
                "autoUpdateProviders",
                "project project:1: worktreeCleanup"
            ]
        );
        assert_eq!(
            settings,
            json!({
                "sidebarAutoSettleAfterDays": 3,
                "projectSettingsOverrides": {"project:1": {"branchNamePrefix": "me"}},
            })
        );
    }

    #[test]
    fn pulling_is_taken_out_as_upstream_reads_it() {
        let mut settings = json!({
            "defaultAutoPull": true,
            "projectAutoPullOverrides": {"older-off": false, "both": false},
            "projectSettingsOverrides": {
                "off": {"defaultAutoPull": false, "branchNamePrefix": "me"},
                "both": {"defaultAutoPull": true},
            },
        });
        let mut folded = settings.clone();
        let pull = separate(&mut settings).pull;
        assert_eq!(
            settings,
            json!({"projectSettingsOverrides": {"off": {"branchNamePrefix": "me"}, "both": {}}})
        );
        let on = |pull: &Pull| {
            ["other", "off", "older-off", "both"].map(|project| pull.is_on(project, false))
        };
        assert!(pull.by_default);
        assert_eq!(on(&pull), [true, false, false, true]);

        folded["projectSettingsFolded"] = true.into();
        folded["defaultAutoPull"] = false.into();
        let pull = separate(&mut folded).pull;
        assert_eq!(on(&pull), [false, false, false, true]);
        // The switch of a project's row counts until it is in the settings.
        assert!(!pull.is_on("row", true));
        assert!(Pull::default().is_on("row", true));
    }
}
