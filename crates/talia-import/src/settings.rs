//! `settings.json` for a second server on the same machine: without secrets,
//! and without what must not be done twice.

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
        "defaultAutoPull",
        "the other server pulls these folders already",
    ),
    (
        "projectAutoPullOverrides",
        "the other server pulls these folders already",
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

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    /// Where a secret has to be entered again, as a path in the settings.
    pub secrets: Vec<String>,
    /// The setting and why it has its default now.
    pub reset: Vec<(String, &'static str)>,
}

/// Changes the settings of the source into those of the copy.
pub(crate) fn separate(settings: &mut Value) -> Changes {
    let mut changes = Changes::default();
    let Some(settings) = settings.as_object_mut() else {
        return changes;
    };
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
    let (sensitive, redacted) = (flagged("sensitive"), flagged("valueRedacted"));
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
}
