//! One change of the settings for every paired server at once, as the web app's "All environments"
//! (`scopedSettings.ts`): what is sent to each, whether a server took it, and which settings are
//! not the same on all of them. A server's payload is made from its own settings: a project's
//! entry is replaced as a whole, and what else is in it there stays.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::preferences::{self, Held};
use crate::settings;
use crate::turns::resume;
use crate::upkeep::background::{self, Activity};
use crate::upkeep::{self, Age, Flag, Rules};
use crate::wire::ModelSelection;

/// `backgroundActivity`, which is one with the settings from before there was one.
pub const BACKGROUND: &str = "backgroundActivity";
/// "Compact idle threads": two keys of the server's, by its age.
pub const COMPACTION: &str = "idleCompaction";

/// The keys of the rows that are not in the table of the preferences.
const ROWS: &[&str] = &[
    "defaultModelSelection",
    "fallbackModelSelection",
    "defaultRuntimeMode",
    "defaultThreadEnvMode",
    "newWorktreesStartFromOrigin",
    "textGenerationModelSelection",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "speechPostProcessingModelSelection",
    "speechProjectCustomWords",
    "snoozePresets",
    "worktreesDirectory",
    "worktreeSubmodules",
    "worktreeCleanup",
    "branchNamingMode",
    "branchNamePrefix",
    "branchNameInstructions",
    "enableProviderUpdateChecks",
    "continueThreadsAfterServerUpdate",
    "autoUpdateProviders",
    "keepAwakeWhileAgentsWork",
    "storageCleanup.browserArtifactsAfterDays",
    "storageCleanup.logsAfterDays",
    BACKGROUND,
    COMPACTION,
];

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A setting's key, which may be a field of an object, for all projects or for one.
    Value { key: String, value: Value },
    /// A project takes over the key again.
    Inherit { key: String },
    /// A rule of the cleanup of worktrees.
    Rule { key: String, value: Value },
    /// A project gets rules of its own for the cleanup of worktrees. They start as those that hold
    /// for it on that server: another server's could delete there what nobody asked to delete.
    OwnRules,
    /// "Compact idle threads".
    Compaction(resume::Mode),
    /// What is sent as it is.
    Patch(Value),
}

impl Change {
    pub fn value(key: &str, value: Value) -> Self {
        let key = key.to_owned();
        Self::Value { key, value }
    }

    /// The payload that makes the change on a server with these settings, for all projects or for
    /// that one of its projects.
    #[must_use]
    pub fn payload(&self, settings: &Value, project: Option<&str>) -> Value {
        match self {
            Self::Value { key, value } => {
                let head = preferences::head(key);
                let field = key
                    .strip_prefix(head)
                    .and_then(|rest| rest.strip_prefix('.'));
                // A field of an object: all projects' patch names it alone, a project's entry is
                // whole.
                let value = match (field, project) {
                    (Some(field), Some(_)) => {
                        let held = preferences::effective(settings, project);
                        let mut whole = held[head].as_object().cloned().unwrap_or_default();
                        whole.insert(field.to_owned(), value.clone());
                        whole.into()
                    }
                    (Some(field), None) => json!({ field: value }),
                    (None, _) => value.clone(),
                };
                match project {
                    Some(project) => {
                        preferences::project_patch(settings, project, head, Some(value))
                    }
                    None => settings::patch(head, value),
                }
            }
            Self::Inherit { key } => {
                let head = preferences::head(key);
                match project {
                    Some(project) => preferences::project_patch(settings, project, head, None),
                    None => json!({"patch": {}}),
                }
            }
            Self::Rule { key, value } => rule(settings, project, key, value),
            Self::OwnRules => match project {
                Some(project) => own_rules(settings, project, held_rules(settings, Some(project))),
                None => json!({"patch": {}}),
            },
            Self::Compaction(mode) => json!({ "patch": resume::patch(settings, *mode) }),
            Self::Patch(payload) => payload.clone(),
        }
    }

    /// The model the change chooses, which not every server may have.
    #[must_use]
    pub fn model(&self) -> Option<ModelSelection> {
        match self {
            Self::Value { value, .. } => settings::selection(value),
            _ => None,
        }
    }
}

/// The rules of the worktrees' cleanup that hold for all projects or for that one.
fn held_rules(settings: &Value, project: Option<&str>) -> Map<String, Value> {
    upkeep::worktree_policy(&preferences::effective(settings, project))
}

fn own_rules(settings: &Value, project: &str, rules: Map<String, Value>) -> Value {
    let own = json!({"mode": "custom", "rules": rules});
    preferences::project_patch(settings, project, "worktreeCleanup", Some(own))
}

/// A rule of the worktrees' cleanup. A policy of its own replaces the stored rules: where there is
/// one, or in a project, all of it is written.
fn rule(settings: &Value, project: Option<&str>, key: &str, value: &Value) -> Value {
    let policy = upkeep::rule_of_worktrees(key)
        && (project.is_some() || !settings["worktreeCleanup"].is_null());
    if !policy {
        return upkeep::storage(key, value.clone());
    }
    let mut rules = held_rules(settings, project);
    rules.insert(key.to_owned(), value.clone());
    match project {
        Some(project) => own_rules(settings, project, rules),
        None => {
            // A policy of the machine goes over its stored rules: both are written, as the web
            // app does.
            let mut payload = upkeep::storage(key, value.clone());
            payload["patch"]["worktreeCleanup"] = json!({"mode": "custom", "rules": rules});
            payload
        }
    }
}

/// Whether a server answered a patch without taking all of it: one that does not know a key drops
/// it and says nothing (`droppedSettingKeys`).
#[must_use]
pub fn dropped(payload: &Value, before: &Value, saved: &Value) -> bool {
    let patch = payload["patch"].as_object();
    patch.into_iter().flatten().any(|(key, value)| {
        if key == BACKGROUND {
            // Servers write this one in their own way.
            return saved.get(key).is_none();
        }
        lost(value, before.get(key), saved.get(key))
    })
}

fn lost(value: &Value, before: Option<&Value>, saved: Option<&Value>) -> bool {
    let array = |one: Option<&Value>| one.is_some_and(Value::is_array);
    match value {
        Value::Null => before.is_some_and(|one| !one.is_null()) && saved == before,
        Value::Object(fields) if !array(before) && !array(saved) => {
            fields.iter().any(|(key, next)| {
                let field = |one: Option<&Value>| one.and_then(|one| one.get(key)).cloned();
                lost(next, field(before).as_ref(), field(saved).as_ref())
            })
        }
        _ => {
            let unchanged = match (value.as_str(), before.and_then(Value::as_str)) {
                (Some(new), Some(old)) => new.trim() == old,
                _ => before == Some(value),
            };
            !unchanged && saved == before
        }
    }
}

/// Another server, as far as its settings are looked at.
pub struct Other<'a> {
    pub name: &'a str,
    pub settings: &'a Value,
    /// The project there, when one is looked at.
    pub project: Option<&'a str>,
}

/// The settings that are not the same on all servers, by the key of their row, with the names of
/// the servers that differ from `mine`. For a project it is what the project has of its own.
#[must_use]
pub fn varied(
    mine: &Value,
    project: Option<&str>,
    others: &[Other<'_>],
) -> BTreeMap<&'static str, Vec<String>> {
    let table = preferences::all().filter(|one| one.held == Held::Server);
    let keys = table.map(|one| one.key).chain(ROWS.iter().copied());
    let rules = upkeep::RULE_KEYS.into_iter().filter(|_| project.is_none());
    keys.chain(rules)
        .filter(|key| project.is_none() || preferences::scoped(key))
        .filter_map(|key| {
            let names: Vec<String> = others
                .iter()
                .filter(|other| !same(key, (mine, project), (other.settings, other.project)))
                .map(|other| other.name.to_owned())
                .collect();
            (!names.is_empty()).then_some((key, names))
        })
        .collect()
}

fn same(key: &str, one: (&Value, Option<&str>), two: (&Value, Option<&str>)) -> bool {
    if let (Some(a), Some(b)) = (one.1, two.1) {
        return own(one.0, a, key) == own(two.0, b, key);
    }
    let (one, two) = (one.0, two.0);
    match key {
        BACKGROUND => Activity::read(one) == Activity::read(two),
        COMPACTION => resume::global_mode(one) == resume::global_mode(two),
        // Said by the rules themselves.
        "worktreeCleanup" => true,
        _ if upkeep::rule_of_worktrees(key) => rule_held(one, key) == rule_held(two, key),
        _ => held(one, key) == held(two, key),
    }
}

/// What a project has of its own under a key.
fn own<'a>(settings: &'a Value, project: &str, key: &str) -> Option<&'a Value> {
    preferences::read(&settings["projectSettingsOverrides"][project], key)
}

/// A setting for all projects; one that a server does not name is as the app shows it there.
fn held(settings: &Value, key: &str) -> Value {
    let said = preferences::read(settings, key).cloned();
    said.or_else(|| {
        let one = preferences::all().find(|one| one.key == key);
        one.map(|one| one.default.json())
    })
    .unwrap_or_default()
}

/// A rule of the cleanup as it holds for all projects, also where a server does not name it.
fn rule_held(settings: &Value, key: &str) -> Value {
    let rules = Rules::read(settings);
    if let Some(flag) = [Flag::Merged, Flag::Unchanged, Flag::Deleted]
        .into_iter()
        .find(|one| one.key() == key)
    {
        return rules.flag(flag).into();
    }
    let ages = [Age::Inactive, Age::Settled];
    match ages.into_iter().find(|one| one.key() == key) {
        Some(age) => rules.age(age).into(),
        None => rules.keep.word().into(),
    }
}

/// The change that gives the other servers what this one has under the key of a row.
#[must_use]
pub fn align(settings: &Value, project: Option<&str>, key: &str) -> Change {
    if let Some(project) = project {
        let head = preferences::head(key);
        return match own(settings, project, head) {
            Some(value) => Change::value(head, value.clone()),
            None => Change::Inherit {
                key: head.to_owned(),
            },
        };
    }
    match key {
        BACKGROUND => Change::Patch(background::whole(settings)),
        COMPACTION => Change::Compaction(resume::global_mode(settings)),
        _ if upkeep::rule_of_worktrees(key) => Change::Rule {
            key: key.to_owned(),
            value: rule_held(settings, key),
        },
        _ => Change::value(key, held(settings, key)),
    }
}

#[cfg(test)]
mod tests;
