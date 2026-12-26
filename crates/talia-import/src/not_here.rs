//! What the other app has and talia has not, in the words of a report: settings,
//! agents, and what only a newer database holds.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};
use talia_store::rusqlite::Connection;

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

pub(crate) const UNKNOWN_SETTING: &str = "talia does not have this setting";

/// A thread that came and that nobody can go on in with its agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unrunnable {
    pub id: String,
    pub title: String,
    /// The name of the agent, for a person.
    pub agent: String,
}

/// How a person knows the agent of a driver.
pub(crate) fn agent(driver: &str) -> &str {
    match driver {
        "githubCopilot" => "GitHub Copilot",
        "cursor" => "Cursor",
        "grok" => "Grok Build (legacy ACP)",
        driver => driver,
    }
}

/// The accounts of the settings, by id, with the agent of each that talia cannot
/// run.
pub(crate) fn accounts(settings: &Value) -> BTreeMap<String, Option<String>> {
    let instances = settings.get("providerInstances").and_then(Value::as_object);
    { instances.into_iter().flatten() }
        .map(|(id, instance)| {
            let driver = instance.get("driver").and_then(Value::as_str);
            (id.clone(), missing(driver.unwrap_or(id)))
        })
        .collect()
}

fn missing(driver: &str) -> Option<String> {
    (!RUNS.contains(&driver)).then(|| agent(driver).to_owned())
}

/// The threads of the list and the account of each. A database of the first
/// generation has none yet: its agents are all known.
pub(crate) fn threads(conn: &Connection) -> Result<Vec<[String; 3]>, talia_store::Error> {
    let mut statement = conn.prepare(
        "SELECT thread_id, title, account FROM (
           SELECT thread_id, title,
             CASE WHEN json_valid(payload_json)
               THEN payload_json ->> '$.modelSelection.instanceId' END AS account,
             CASE WHEN json_valid(payload_json)
               THEN payload_json ->> '$.lineage.parentThreadId' END AS parent
           FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL)
         WHERE account IS NOT NULL AND parent IS NULL ORDER BY title, thread_id",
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
    accounts: &BTreeMap<String, Option<String>>,
) -> Vec<Unrunnable> {
    { threads.into_iter() }
        .filter_map(|[id, title, account]| {
            let agent = match accounts.get(&account) {
                Some(agent) => agent.clone(),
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
    // One by one: what does not read in one says nothing of the others.
    for (key, value) in settings.as_object().into_iter().flatten() {
        if OLDER_SETTINGS.contains(&key.as_str()) {
            continue;
        }
        let Ok(read) = schema.decode(&json!({ key: value })) else {
            continue;
        };
        compare(key, value, read.get(key), &mut found);
    }
    found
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
                compare(&format!("{place}.{key}"), value, ours.get(key), found);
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
        let theirs = json!({
            "deleteOldToolCalls": true,
            "eagerMcpServers": ["tracker"],
            "sidebarAutoSettleAfterDays": 3,
            "notSaid": null,
            "providers": {"codex": {"binaryPath": "/bin/codex"}},
            "providerInstances": {"work": {
                "driver": "githubCopilot", "config": {"only": "there"},
            }},
            "projectSettingsOverrides": {"p": {
                "mcpServers": {"tracker": tracker}, "defaultThreadEnvMode": "worktree",
            }},
        });
        assert_eq!(
            settings(&theirs),
            [
                "deleteOldToolCalls",
                "eagerMcpServers",
                "projectSettingsOverrides.p.mcpServers.tracker.eager",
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
