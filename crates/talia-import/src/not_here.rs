//! What the other app has and talia has not, in the words of a report: settings,
//! agents, and what only a newer database holds.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Map, Value, json};
use talia_schema::Schema;
use talia_store::rusqlite::Connection;

use crate::settings::name_of;

/// The drivers of the agents that talia runs. A test holds it against the
/// crates that bring one.
const RUNS: &[&str] = &[
    "acpRegistry",
    "antigravity",
    "claudeAgent",
    "codex",
    "fx",
    "kiro",
    "muse",
    "opencode",
    "pi",
];

/// Settings of older files, which a server reads in another way.
const OLDER_SETTINGS: &[&str] = &["providers", "bitbucket", "github"];

const PROJECTS: &str = "projectSettingsOverrides";
pub(crate) const ACCOUNTS: &str = "providerInstances.";

pub(crate) const UNKNOWN_SETTING: &str = "talia does not have this setting";

/// A thread that came and that nobody can go on in with its agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unrunnable {
    pub id: String,
    pub title: String,
    /// The name of the agent, for a person.
    pub agent: String,
}

/// An account of the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Account {
    /// What a person called it.
    pub name: String,
    /// Its agent, where talia cannot run that.
    pub missing: Option<String>,
}

/// Its account is one of the other app's own. talia runs the same agent from the
/// ACP Registry.
pub(crate) const COPILOT: &str = "GitHub Copilot";

/// Whether this place in the settings is one of an account whose agent talia
/// cannot run.
pub(crate) fn is_of_none(path: &str, accounts: &BTreeMap<String, Account>) -> bool {
    let of = path.strip_prefix(ACCOUNTS).unwrap_or_default();
    { accounts.iter() }
        .filter(|(_, account)| account.missing.is_some())
        .any(|(id, _)| {
            of.strip_prefix(id.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
        })
}

pub(crate) fn runs(driver: &str) -> bool {
    RUNS.contains(&driver)
}

/// How a person knows the agent of a driver (`PROVIDER_DISPLAY_NAMES`).
fn agent(driver: &str) -> &str {
    match driver {
        "githubCopilot" => COPILOT,
        "cursor" => "Grok Build",
        "grok" => "Grok Build (legacy ACP)",
        driver => driver,
    }
}

/// The accounts of the settings, by id.
pub(crate) fn accounts(settings: &Value) -> BTreeMap<String, Account> {
    let instances = settings.get("providerInstances").and_then(Value::as_object);
    { instances.into_iter().flatten() }
        .map(|(id, instance)| {
            let driver = instance.get("driver").and_then(Value::as_str);
            let driver = driver.unwrap_or(id);
            let agent = agent(driver);
            let account = Account {
                name: name_of(id, instance, driver, agent),
                missing: (!runs(driver)).then(|| agent.to_owned()),
            };
            (id.clone(), account)
        })
        .collect()
}

/// The threads of the list (`isListedThreadLineage`) and the account of each,
/// also of those of the first generation that are not converted yet.
pub(crate) fn threads(conn: &Connection) -> Result<Vec<[String; 3]>, talia_store::Error> {
    let mut statement = conn.prepare(
        "WITH
           listed AS (
             SELECT thread_id, title,
               CASE WHEN json_valid(payload_json) THEN payload_json END AS said
             FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL),
           older AS (
             SELECT thread_id, title,
               CASE WHEN json_valid(model_selection_json) THEN model_selection_json END AS said
             FROM projection_threads WHERE deleted_at IS NULL AND thread_id NOT IN (
               SELECT thread_id FROM orchestration_v2_projection_threads))
         SELECT thread_id, title, CAST(account AS TEXT) FROM (
           SELECT thread_id, title, said ->> '$.modelSelection.instanceId' AS account
           FROM listed
           WHERE coalesce(said ->> '$.lineage.relationshipToParent', '') <> 'subagent'
             AND NOT coalesce(said ->> '$.lineage.sideChat', 0)
             AND NOT coalesce(said ->> '$.lineage.workflowStep', 0)
           UNION ALL
           SELECT thread_id, title, coalesce(said ->> '$.instanceId', said ->> '$.provider')
           FROM older)
         WHERE account IS NOT NULL ORDER BY title, thread_id",
    )?;
    // Only a report reads them: a damaged name does not stop the import.
    let threads = statement.query_map([], |row| {
        let text = |column: usize| -> talia_store::rusqlite::Result<String> {
            let bytes = row.get_ref(column)?.as_bytes_or_null()?;
            Ok(String::from_utf8_lossy(bytes.unwrap_or_default()).into_owned())
        };
        Ok([text(0)?, text(1)?, text(2)?])
    })?;
    Ok(threads.collect::<Result<_, _>>()?)
}

/// Those of `threads` whose agent talia cannot run. The first account of an agent
/// has its driver's name, also where the settings do not have it.
pub(crate) fn unrunnable(
    threads: Vec<[String; 3]>,
    accounts: &BTreeMap<String, Account>,
) -> Vec<Unrunnable> {
    { threads.into_iter() }
        .filter_map(|[id, title, account]| {
            let agent = match accounts.get(&account) {
                Some(account) => account.missing.clone(),
                None => NOT_RUN
                    .contains(&&*account)
                    .then(|| agent(&account).to_owned()),
            }?;
            Some(Unrunnable { id, title, agent })
        })
        .collect()
}

/// The drivers that a thread names though no settings do. Any other name is that
/// of an account that was removed.
const NOT_RUN: &[&str] = &["githubCopilot", "cursor", "grok"];

/// The places of the settings that talia's own do not have. A server leaves them
/// out when it reads the file.
pub(crate) fn settings(settings: &Value) -> Vec<String> {
    let mut found = Vec::new();
    let Some(schema) = talia_schema::schema("ServerSettings") else {
        return found;
    };
    for (key, value) in settings.as_object().into_iter().flatten() {
        if OLDER_SETTINGS.contains(&key.as_str()) {
            continue;
        }
        if key != PROJECTS {
            look(&schema, &[key.as_str()], &long(key, value), &mut found);
            continue;
        }
        for (project, own) in value.as_object().into_iter().flatten() {
            for (setting, value) in own.as_object().into_iter().flatten() {
                let place = [key.as_str(), project, setting];
                if !is_kept_unread(&schema, &place) {
                    look(&schema, &place, &long(setting, value), &mut found);
                } else if !value.is_null() {
                    found.push(place.join("."));
                }
            }
        }
    }
    found
}

/// The setting without the MCP servers in the short form of other agents, which
/// a server reads first (`readMcpServerSnippet`).
fn long<'a>(setting: &str, value: &'a Value) -> Cow<'a, Value> {
    match value.as_object().filter(|_| setting == "mcpServers") {
        Some(servers) => {
            let long = { servers.iter() }
                .filter(|(_, server)| !server.is_object() || server.get("transport").is_some());
            Cow::Owned(
                long.map(|(id, server)| (id.clone(), server.clone()))
                    .collect(),
            )
        }
        None => Cow::Borrowed(value),
    }
}

/// `value` alone at its place in the settings, as talia reads it: `None` where
/// that is no setting that it has. `Err` when it cannot be read.
fn read(schema: &Schema, place: &[&str], value: &Value) -> Result<Option<Value>, ()> {
    let settings = place.iter().rev().fold(value.clone(), |value, key| {
        Value::Object(Map::from_iter([((*key).to_owned(), value)]))
    });
    let read = schema.decode(&settings).map_err(|_| ())?;
    let at = |place: &[&str]| place.iter().try_fold(&read, |at, key| at.get(key));
    // One of a project that cannot be read is no error: it is left out whole.
    if let [PROJECTS, _, _, ..] = place
        && at(&place[..3]).is_none()
    {
        return Err(());
    }
    Ok(at(place).cloned())
}

/// Whether a project keeps this setting of its own whatever is in it, as it does
/// with those that it does not know (`keepUnknownOverrideKeys`).
fn is_kept_unread(schema: &Schema, place: &[&str]) -> bool {
    // No setting is like this.
    let nothing = json!([{ "?": 0 }]);
    read(schema, place, &nothing) == Ok(Some(nothing))
}

fn look(schema: &Schema, place: &[&str], value: &Value, found: &mut Vec<String>) {
    if let Ok(ours) = read(schema, place, value) {
        compare(&place.join("."), value, ours.as_ref(), found);
        return;
    }
    // One that cannot be read says nothing of those beside it.
    for (key, value) in value.as_object().into_iter().flatten() {
        look(schema, &[place, &[key.as_str()]].concat(), value, found);
    }
}

/// Whether a server reads `key` of `place` in another way than by its name: an
/// older name of `instanceId`, a path that it moves into `config`, and the place
/// of a secret in a password manager, which becomes the value.
fn is_older(place: &str, key: &str, ours: &Map<String, Value>) -> bool {
    match key {
        "provider" => ours.contains_key("instanceId"),
        "secret" => ours.get("value").is_some_and(Value::is_object),
        "binaryPath" => { place.strip_prefix(ACCOUNTS) }.is_some_and(|id| !id.contains('.')),
        _ => false,
    }
}

fn compare(place: &str, theirs: &Value, ours: Option<&Value>, found: &mut Vec<String>) {
    let Some(ours) = ours else {
        if !theirs.is_null() {
            found.push(place.to_owned());
        }
        return;
    };
    match (theirs, ours) {
        (Value::Object(theirs), Value::Object(ours)) => {
            for (key, value) in theirs {
                if !is_older(place, key, ours) {
                    compare(&format!("{place}.{key}"), value, ours.get(key), found);
                }
            }
        }
        (Value::Array(theirs), Value::Array(ours)) if theirs.len() == ours.len() => {
            for (nth, (theirs, ours)) in theirs.iter().zip(ours).enumerate() {
                compare(&format!("{place}.{nth}"), theirs, Some(ours), found);
            }
        }
        _ => {}
    }
}

/// What only a newer database has, a table or a column, for a person. `None`
/// for what nobody ever saw.
pub(crate) fn in_words(name: &str) -> Option<&str> {
    match name {
        "scheduled_tasks.created_from_json" => {
            Some("in which chat each scheduled task was made (the tasks themselves came)")
        }
        "orchestration_v2_effect_outbox.deleted_thread_cleanup" => None,
        name => Some(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_that_talia_does_not_have_are_named() {
        let tracker = json!({
            "enabled": true, "eager": true,
            "transport": {"type": "http", "url": "https://mcp.invalid"},
        });
        let sse = json!({"transport": {"type": "sse", "url": "https://mcp.invalid"}});
        let short = json!({"command": "npx", "args": ["tracker"]});
        let in_a_manager = json!({
            "name": "KEY", "value": "", "sensitive": true,
            "secret": {"provider": "1password", "reference": "op://a/b"},
        });
        let theirs = json!({
            "deleteOldToolCalls": true,
            "eagerMcpServers": ["tracker"],
            // One that talia cannot read hides nothing of the others.
            "mcpServers": {"short": short, "sse": sse, "tracker": tracker},
            "sidebarAutoSettleAfterDays": 3,
            "notSaid": null,
            "providers": {"codex": {"binaryPath": "/bin/codex"}},
            "providerInstances": {
                "work": {"driver": "githubCopilot", "config": {"only": "there"}},
                // Read in another way.
                "codex": {
                    "driver": "codex", "binaryPath": "/bin/codex", "environment": [in_a_manager],
                },
            },
            "textGenerationModelSelection": {"provider": "codex", "model": "one"},
            "projectSettingsOverrides": {
                "p": {
                    "mcpServers": {"short": short, "sse": sse, "tracker": tracker},
                    "defaultThreadEnvMode": "worktree",
                    "deleteOldToolCalls": true,
                    "disabledSkills": {"not": "a list"},
                },
                "q": {"defaultRuntimeMode": "careless", "later": 1, "notSaid": null},
            },
        });
        assert_eq!(
            settings(&theirs),
            [
                "deleteOldToolCalls",
                "eagerMcpServers",
                "mcpServers.tracker.eager",
                "projectSettingsOverrides.p.mcpServers.tracker.eager",
                "projectSettingsOverrides.p.deleteOldToolCalls",
                "projectSettingsOverrides.q.later",
            ]
        );
        assert_eq!(settings(&json!({})), [""; 0]);
        assert_eq!(settings(&json!([])), [""; 0]);
    }

    #[test]
    fn what_only_a_newer_database_has_is_said_in_words() {
        let told = in_words("scheduled_tasks.created_from_json").unwrap();
        assert!(!told.contains('_'), "{told}");
        assert_eq!(
            in_words("orchestration_v2_effect_outbox.deleted_thread_cleanup"),
            None
        );
        assert_eq!(in_words("later_releases"), Some("later_releases"));
    }

    #[test]
    fn the_threads_of_the_list_are_named_with_their_account() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orchestration_v2_projection_threads
               (thread_id TEXT NOT NULL, title TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE projection_threads
               (thread_id TEXT NOT NULL, title TEXT, deleted_at TEXT, model_selection_json TEXT);
             INSERT INTO projection_threads VALUES
               ('one', 'converted', NULL, '{\"instanceId\": \"older\"}'),
               ('old', 'old', NULL, '{\"instanceId\": \"work\"}'),
               ('oldest', 'oldest', NULL, '{\"provider\": \"cursor\", \"model\": \"one\"}'),
               ('old gone', 'old gone', 'now', '{\"provider\": \"cursor\"}'),
               ('old broken', 'old broken', NULL, 'no');",
        )
        .unwrap();
        let of = |lineage: Value| {
            json!({"modelSelection": {"instanceId": "work"}, "lineage": lineage}).to_string()
        };
        for (id, payload) in [
            (
                "one",
                of(json!({"parentThreadId": null, "relationshipToParent": null})),
            ),
            (
                "fork",
                of(json!({"parentThreadId": "one", "relationshipToParent": "fork"})),
            ),
            (
                "under",
                of(json!({"parentThreadId": "one", "relationshipToParent": "subagent"})),
            ),
            (
                "side",
                of(json!({"parentThreadId": "one", "sideChat": true})),
            ),
            ("step", of(json!({"workflowStep": true}))),
            (
                "number",
                json!({"modelSelection": {"instanceId": 5}}).to_string(),
            ),
            ("nobody", "{}".to_owned()),
            ("broken", "no".to_owned()),
        ] {
            let sql = "INSERT INTO orchestration_v2_projection_threads VALUES (?1, ?1, NULL, ?2)";
            conn.execute(sql, [id, &payload]).unwrap();
        }
        let named: Vec<(String, String)> = { threads(&conn).unwrap().into_iter() }
            .map(|[id, _, account]| (id, account))
            .collect();
        let expected = [
            ("fork", "work"),
            ("number", "5"),
            ("old", "work"),
            ("oldest", "cursor"),
            ("one", "work"),
        ];
        assert_eq!(
            named,
            expected.map(|(id, account)| (id.to_owned(), account.to_owned()))
        );
    }

    /// Every crate that brings an agent, and no other.
    #[test]
    fn talia_runs_these_agents() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut drivers = Vec::new();
        for one in std::fs::read_dir(crates).unwrap() {
            let sources = one.unwrap().path().join("src");
            let Ok(feature) = std::fs::read_to_string(sources.join("feature.rs")) else {
                continue;
            };
            if !feature.contains("slot::<DriverList>().0.push") {
                continue;
            }
            let named = ["lib.rs", "adapter.rs", "flavor.rs"]
                .iter()
                .find_map(|file| {
                    let text = std::fs::read_to_string(sources.join(file)).ok()?;
                    let name = text.split("const DRIVER: &str = \"").nth(1)?;
                    Some(name.split('"').next()?.to_owned())
                });
            drivers.push(named.unwrap_or_else(|| panic!("{} names no driver", sources.display())));
        }
        drivers.sort();
        assert_eq!(drivers, RUNS);
    }
}
