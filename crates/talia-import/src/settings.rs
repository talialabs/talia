//! `settings.json` for a second server on the same machine: without secrets,
//! and without what must not be done twice.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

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
    "KEYS",
    "TOKEN",
    "TOKENS",
    "SECRET",
    "SECRETS",
    "CREDENTIAL",
    "CREDENTIALS",
    "CREDS",
    "AUTHORIZATION",
    "COOKIE",
    "COOKIES",
];
/// The same, for what is a number at times.
const PASSWORD_NAMES: &[&str] = &["PASSWORD", "PASSWORDS", "PASSWD", "PASSPHRASE"];
/// Parts that say it only when they stand alone: `BYPASS` and `PATH` do not.
const SECRET_PARTS: &[&str] = &["PASS", "PWD", "PAT", "HEADERS"];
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
    "xapp-",
    "xai-",
    "gsk_",
    "hf_",
    "AIza",
    "AKIA",
    "ASIA",
    "eyJ",
    "npm_",
    "pypi-",
    "lin_api_",
    "ntn_",
];
/// None of them is shorter. `sk_SK.UTF-8` is a language.
const SHORTEST_KEY: usize = 20;
/// What stands before a key in a header.
const SCHEMES: &[&str] = &["bearer", "basic", "token"];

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
    (
        "deleteOldToolCalls",
        "deletes for good, so talia asks before it is on",
    ),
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
    read_pasted(settings);
    if let Some(projects) = settings
        .get_mut("projectSettingsOverrides")
        .and_then(Value::as_object_mut)
    {
        for (project, own) in projects {
            if let Some(own) = own.as_object_mut() {
                reset(own, &format!("project {project}: "), &mut changes);
                read_pasted(own);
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

/// Whether a variable or a header holds a secret that nobody marked as one. One
/// that only says where a secret is, as `GOOGLE_APPLICATION_CREDENTIALS` does, is
/// none.
fn is_secret(name: &str, value: &str) -> bool {
    let file = Path::new(value);
    if value.is_empty() || (file.is_absolute() && file.exists()) {
        return false;
    }
    holds_key(value) || is_named_secret(name, value)
}

fn is_named_secret(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    // `OPENAI_API_KEY_2` and `GITHUB_TOKEN2` are two of the same.
    let parts: Vec<&str> = { name.split(|c: char| !c.is_ascii_alphanumeric()) }
        .map(|part| part.trim_end_matches(|c: char| c.is_ascii_digit()))
        .filter(|part| !part.is_empty())
        .collect();
    let ends =
        |ends: &[&str]| { parts.iter() }.any(|part| ends.iter().any(|it| part.ends_with(it)));
    // A limit, a switch, or where a key is: `MAX_OUTPUT_TOKENS`.
    let is_number = value.len() < 12 && value.bytes().all(|byte| byte.is_ascii_digit());
    let is_plain = is_number || ["true", "false"].contains(&value) || value.starts_with("~/");
    // It names a setting of git, whose value is in another variable.
    let of_git = name.starts_with("GIT_CONFIG_KEY_");
    ends(PASSWORD_NAMES)
        || parts.iter().any(|part| SECRET_PARTS.contains(part))
        // `NPM_AUTH`, and not `AUTH_METHOD`.
        || parts.last() == Some(&"AUTH") && !is_plain
        || ends(SECRET_NAMES) && !is_plain && !of_git
}

/// Whether a key that says itself what it is stands anywhere in a value, also as
/// one of the headers that a variable lists or as what `${NAME:-…}` falls back to.
fn holds_key(value: &str) -> bool {
    let is_key = |word: &str| {
        let word = word.trim_start_matches('-');
        word.len() >= SHORTEST_KEY && SECRET_VALUES.iter().any(|it| word.starts_with(it))
    };
    let has_scheme = |entry: &str| {
        let words: Vec<&str> = entry.split_whitespace().collect();
        matches!(words[..], [scheme, _] if SCHEMES.contains(&&*scheme.to_ascii_lowercase()))
    };
    let mut entries = value.split([':', '=', ',', ';', '"', '\'', '{', '}', '\n']);
    value.contains("-----BEGIN")
        || entries.any(|entry| has_scheme(entry) || entry.split_whitespace().any(is_key))
}

/// Whether a value is nothing but the name of a variable to fill in, alone or
/// after a scheme (as `REFERENCE` of `AgentMcpServers.ts`). What it falls back to
/// may be a key.
fn is_filled_in(value: &str) -> bool {
    let name = match value.split_once(' ') {
        Some((scheme, name)) if SCHEMES.contains(&&*scheme.to_ascii_lowercase()) => name,
        _ => value,
    };
    let name = name.strip_prefix("${").and_then(|it| it.strip_suffix('}'));
    name.is_some_and(|name| {
        let name = name.strip_prefix("env:").unwrap_or(name);
        let name = name.strip_suffix(":-").unwrap_or(name);
        let mut letters = name.bytes();
        letters
            .next()
            .is_some_and(|it| it == b'_' || it.is_ascii_alphabetic())
            && letters.all(|it| it == b'_' || it.is_ascii_alphanumeric())
    })
}

/// What a server reads of an MCP server that is written as other agents write
/// one (`readMcpServerSnippet`).
const PASTED: &[&str] = &[
    "enabled",
    "disabled",
    "command",
    "args",
    "env",
    "url",
    "serverUrl",
    "headers",
    "oauth",
];

/// MCP servers that are written so, with their variables in talia's own form.
/// What no server reads of them goes: it may be a key too.
fn read_pasted(settings: &mut Map<String, Value>) {
    let servers = settings
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut);
    for server in servers.into_iter().flat_map(Map::values_mut) {
        let Some(server) = server.as_object_mut() else {
            continue;
        };
        if let Some(transport) = server.get_mut("transport") {
            if let Some(transport) = transport.as_object_mut() {
                list_variables(transport);
            }
            continue;
        }
        server.retain(|key, _| PASTED.contains(&key.as_str()));
        list_variables(server);
    }
}

/// `{NAME: value}` as a list of variables. Each header is a secret.
fn list_variables(server: &mut Map<String, Value>) {
    for key in ["env", "headers"] {
        let Some(Value::Object(entries)) = server.get_mut(key) else {
            continue;
        };
        let entries = std::mem::take(entries).into_iter();
        let list = entries.map(|(name, value)| match key {
            "headers" => json!({ "name": name, "value": value, "sensitive": true }),
            _ => json!({ "name": name, "value": value }),
        });
        let list: Value = list.collect();
        server.insert(key.to_owned(), list);
    }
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
    let filled_in = text("value").is_some_and(is_filled_in);
    let unmarked = !flagged("sensitive")
        && !filled_in
        && matches!((text("name"), text("value")), (Some(name), Some(value)) if is_secret(name, value));
    let (sensitive, redacted) = (flagged("sensitive") || unmarked, flagged("valueRedacted"));
    if unmarked {
        // What is entered again is kept as a secret.
        object.insert("sensitive".to_owned(), Value::from(true));
    }
    let is_text = object.get("value").is_none_or(Value::is_string);
    if (sensitive || redacted) && is_text && !filled_in {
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
                of("PLAIN", "sk-typed-secret-made-up"),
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
                of("EMPTY_TOKEN", ""),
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

    /// Other agents write the variables of a server as `{NAME: value}`.
    #[test]
    fn a_secret_of_a_server_that_was_pasted_in_goes_too() {
        let mut settings = json!({
            "mcpServers": {
                "local": {"command": "tracker", "args": ["serve"], "env": {
                    "TRACKER_TOKEN": "typed-secret", "TRACKER_TEAM": "shown",
                    "OTHER_TOKEN": "${env:OTHER_TOKEN}", "THIRD_TOKEN": "${THIRD:-typed-secret}",
                }},
                // Its name is no list of variables.
                "env": {"url": "https://one.example", "headers": {
                    "Authorization": "Bearer ${TRACKER_TOKEN}", "X-Any": "typed-secret",
                }},
            },
            "projectSettingsOverrides": {"p": {"mcpServers": {
                "pasted": {
                    "serverUrl": "https://two.example", "headers": {"X-Any": "typed-secret"},
                    // Nobody reads this.
                    "auth": {"CLIENT_SECRET": "typed-secret"},
                },
                "ours": {"transport": {"url": "https://three.example", "headers": [
                    {"name": "X-Auth", "value": "typed-secret"},
                    {"name": "Authorization", "value": "Bearer ${TRACKER_TOKEN}"},
                ]}},
            }}},
        });
        let changes = separate(&mut settings);
        assert_eq!(
            changes.secrets,
            [
                "mcpServers.local.env.TRACKER_TOKEN",
                "mcpServers.local.env.THIRD_TOKEN",
                "mcpServers.env.headers.X-Any",
                "projectSettingsOverrides.p.mcpServers.pasted.headers.X-Any",
                "projectSettingsOverrides.p.mcpServers.ours.transport.headers.X-Auth",
            ]
        );
        let marked = |name: &str| json!({"name": name, "value": "", "sensitive": true});
        let filled = "Bearer ${TRACKER_TOKEN}";
        let servers = &settings["mcpServers"];
        assert_eq!(
            servers["local"]["env"],
            json!([
                marked("TRACKER_TOKEN"),
                {"name": "TRACKER_TEAM", "value": "shown"},
                {"name": "OTHER_TOKEN", "value": "${env:OTHER_TOKEN}"},
                marked("THIRD_TOKEN"),
            ])
        );
        assert_eq!(
            servers["env"]["headers"],
            json!([
                {"name": "Authorization", "value": filled, "sensitive": true},
                marked("X-Any"),
            ])
        );
        let own = &settings["projectSettingsOverrides"]["p"]["mcpServers"];
        assert_eq!(own["pasted"]["headers"], json!([marked("X-Any")]));
        assert_eq!(
            own["ours"]["transport"]["headers"],
            json!([marked("X-Auth"), {"name": "Authorization", "value": filled}])
        );
        assert!(!format!("{settings}{changes:?}").contains("typed-secret"));
    }

    #[test]
    fn a_secret_is_told_by_its_name_or_by_itself() {
        for (name, value) in [
            ("GEMINI_API_KEYS", "one,two"),
            ("GITHUB_TOKEN2", "one"),
            ("X-Api-Key", "one"),
            ("DB_PASS", "one"),
            ("MYSQL_PWD", "1234"),
            ("LOGIN_PASSWORD", "true"),
            ("DB_PASSWORD", "~/one"),
            ("ANY", "~/one --header 'x-one: Bearer one'"),
            ("AZURE_DEVOPS_EXT_PAT", "one"),
            ("NPM_AUTH", "one"),
            ("ANTHROPIC_CUSTOM_HEADERS", "x-one: two"),
            ("ANY", "bearer one"),
            ("ANY", "Token one"),
            ("GIT_CONFIG_VALUE_0", "Authorization: Basic one"),
            ("ANY", "x-one: sk-made-up-made-up-made-up"),
            ("ANY", "${ONE:-sk-made-up-made-up-made-up}"),
            ("ANY", "-----BEGIN ONE-----"),
        ] {
            assert!(is_secret(name, value), "{name}={value} stays");
        }
        for (name, value) in [
            ("LANG", "sk_SK.UTF-8"),
            ("CLAUDE_CODE_API_KEY_HELPER_TTL_MS", "3600000"),
            ("CLAUDE_CODE_SKIP_AUTH", "true"),
            ("CODEX_AUTH_METHOD", "chatgpt"),
            ("GIT_CONFIG_KEY_0", "http.proxy"),
            ("SSH_KEY_FILE", "~/keys/one"),
            ("BYPASS", "one"),
            ("CLASSPATH", "one"),
            ("ANTHROPIC_MODEL", "claude-made-up-1-20250101"),
            ("ANY", "the basic one of them"),
        ] {
            assert!(!is_secret(name, value), "{name}={value} goes");
        }
        for value in ["${ONE}", "${env:_one1}", "Token ${ONE}", "bearer ${ONE:-}"] {
            assert!(is_filled_in(value), "{value} goes");
        }
        for value in [
            "",
            "ONE",
            "${}",
            "${1}",
            "${ONE:-one}",
            "x ${ONE}",
            "${ONE} ",
        ] {
            assert!(!is_filled_in(value), "{value} stays");
        }
    }

    #[test]
    fn what_both_would_do_is_off() {
        let mut settings = json!({
            "storageCleanup": {"worktreeOnMerge": true},
            "worktreesDirectory": "",
            "autoUpdateProviders": true,
            "deleteOldToolCalls": true,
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
                "deleteOldToolCalls",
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
