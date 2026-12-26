//! One change of the settings for every paired server at once, as the web app's "All environments"
//! (`scopedSettings.ts`): what is sent to each, whether a server took it, and which settings are
//! not the same on all of them. A server's payload is made from its own settings: a project's
//! entry is replaced as a whole, and what else is in it there stays.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::catalog::MODES;
use crate::preferences::{self, Control, Held};
use crate::project_setup::{ACCESS, MERGE_METHODS, SUBMODULE_MODES};
use crate::settings;
use crate::threads::Mode as Workspace;
use crate::turns::resume;
use crate::upkeep::background::{self, Activity};
use crate::upkeep::{self, Age, Flag, Keep, Naming, Rules};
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
    "enableDeviceSupport",
    "enableAgentDeviceAccess",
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

/// Whether a project has rules of its own there for the cleanup of worktrees. A rule given to one
/// that is turned off, or that takes over what holds for all, would make it delete.
#[must_use]
pub fn has_own_rules(settings: &Value, project: &str) -> bool {
    own(settings, project, "worktreeCleanup").is_some_and(|own| own["mode"] == "custom")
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

/// A server where a setting is not what it is on the one that is looked at, and what it is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    pub name: String,
    pub value: String,
}

/// A setting that is not the same on all servers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Varied {
    pub on: Vec<Elsewhere>,
    /// What holds differs. Not so for a project that has of its own on one server what it takes
    /// over from all projects on another.
    pub mixed: bool,
    /// [`align`] brings the others in line. It cannot where a project has nothing of its own and
    /// the servers' settings for all projects differ.
    pub aligns: bool,
}

/// One server's settings, with those that hold for the project where one is looked at.
struct Side<'a> {
    settings: &'a Value,
    project: Option<&'a str>,
    effective: Cow<'a, Value>,
}

impl<'a> Side<'a> {
    fn of(settings: &'a Value, project: Option<&'a str>) -> Self {
        let effective = match project {
            Some(_) => Cow::Owned(preferences::effective(settings, project)),
            None => Cow::Borrowed(settings),
        };
        Self {
            settings,
            project,
            effective,
        }
    }

    fn own(&self, key: &str) -> Option<&Value> {
        self.project
            .and_then(|project| own(self.settings, project, key))
    }

    /// What the project does with its worktrees; none where it takes over what all do.
    fn mode(&self) -> Option<&str> {
        self.own("worktreeCleanup")?["mode"].as_str()
    }

    /// What holds under the key, and what a row calls it.
    fn said(&self, key: &str) -> String {
        let words = words(key, &self.effective);
        match self.project {
            Some(_) if !upkeep::rule_of_worktrees(key) && self.own(key).is_none() => {
                format!("{words}, as all projects")
            }
            _ => words,
        }
    }
}

/// The settings that are not the same on all servers, by the key of their row, with the servers
/// that differ from `mine` and what they have.
#[must_use]
pub fn varied(
    mine: &Value,
    project: Option<&str>,
    others: &[Other<'_>],
) -> BTreeMap<&'static str, Varied> {
    let mine = Side::of(mine, project);
    let others: Vec<(&str, Side<'_>)> = { others.iter() }
        .map(|other| (other.name, Side::of(other.settings, other.project)))
        .collect();
    let table = preferences::all().filter(|one| one.held == Held::Server);
    let keys = table.map(|one| one.key).chain(ROWS.iter().copied());
    keys.filter(|key| project.is_none() || preferences::scoped(key))
        .chain(upkeep::RULE_KEYS)
        .filter_map(|key| {
            let mut found = Varied::default();
            for (name, other) in &others {
                let mixed = match key {
                    // Its rules have rows of their own: here it is what the project does.
                    "worktreeCleanup" => mine.mode() != other.mode(),
                    _ => !same(key, &mine.effective, &other.effective),
                };
                let aligns = match project {
                    // "Use this everywhere" gives what holds here, not the way back to what holds
                    // for all projects there, which may be a wider access.
                    Some(_) if key != ACCESS => mine.own(key) != other.own(key),
                    _ => mixed,
                };
                if mixed || aligns {
                    found.on.push(Elsewhere {
                        name: (*name).to_owned(),
                        value: other.said(key),
                    });
                }
                found.mixed |= mixed;
                found.aligns |= aligns;
            }
            (!found.on.is_empty()).then_some((key, found))
        })
        .collect()
}

/// Whether the same holds under a key.
fn same(key: &str, one: &Value, two: &Value) -> bool {
    match key {
        BACKGROUND => Activity::read(one) == Activity::read(two),
        COMPACTION => resume::global_mode(one) == resume::global_mode(two),
        // Said by the rules themselves.
        "worktreeCleanup" => true,
        _ if upkeep::rule_of_worktrees(key) => rule_held(one, key) == rule_held(two, key),
        _ => held(one, key) == held(two, key),
    }
}

/// What a row calls the default of its setting, where something else holds for all projects.
#[must_use]
pub fn default_said(settings: &Value, key: &str) -> Option<String> {
    let nothing = json!({});
    (!same(key, settings, &nothing)).then(|| words(key, &nothing))
}

/// What a row calls the value that holds for all projects, or for one.
#[must_use]
pub fn value_said(settings: &Value, project: Option<&str>, key: &str) -> String {
    words(key, &preferences::effective(settings, project))
}

/// What a row calls the value that holds under its key (`formatValue`).
fn words(key: &str, settings: &Value) -> String {
    match key {
        BACKGROUND => {
            let now = Activity::read(settings);
            let own = now.custom().then_some("Advanced");
            return own.unwrap_or(now.profile.label()).to_owned();
        }
        COMPACTION => return resume::global_mode(settings).label().to_owned(),
        "worktreeCleanup" => {
            return match settings[key]["mode"].as_str() {
                Some("off") => "Off",
                Some(_) => "Custom",
                None => "Not set",
            }
            .to_owned();
        }
        _ => {}
    }
    let value = if upkeep::rule_of_worktrees(key) {
        rule_held(settings, key)
    } else {
        held(settings, key)
    };
    if in_days(key) {
        return match value.as_u64() {
            Some(1) => "1 day".to_owned(),
            Some(days) => format!("{days} days"),
            None => "Never".to_owned(),
        };
    }
    let control = preferences::all().find(|one| one.key == key);
    match control.map(|one| &one.control) {
        Some(Control::Select(choices)) => {
            let chosen = { choices.iter() }.find(|choice| choice.value.json() == value);
            if let Some(chosen) = chosen {
                return chosen.label.to_owned();
            }
        }
        Some(Control::Nullable { .. }) => return on_or_off(!value.is_null()),
        Some(Control::Number { unit, .. }) if value.is_number() => {
            return format!("{value} {unit}").trim_end().to_owned();
        }
        _ => {}
    }
    match &value {
        Value::Null => unset(key).to_owned(),
        Value::Bool(on) => on_or_off(*on),
        Value::String(word) if word.is_empty() => "Empty".to_owned(),
        Value::String(word) => named(key, word).unwrap_or(word).to_owned(),
        Value::Number(number) => number.to_string(),
        Value::Array(all) if all.len() == 1 => "1 item".to_owned(),
        Value::Array(all) => format!("{} items", all.len()),
        Value::Object(one) => match one.get("model").and_then(Value::as_str) {
            Some(model) => model.to_owned(),
            None => "Custom".to_owned(),
        },
    }
}

fn on_or_off(on: bool) -> String {
    if on { "On" } else { "Off" }.to_owned()
}

fn in_days(key: &str) -> bool {
    key.ends_with("AfterDays")
}

/// What a value that is none means.
fn unset(key: &str) -> &'static str {
    match key {
        "defaultModelSelection" => "Automatic",
        "sourceControlWriterModelSelection" => "Text generation model",
        "reviewGuideModelSelection" => "Source control writer model",
        "pullRequestMergeMethod" => "Last selected",
        _ => "Not set",
    }
}

/// What the lists call one of their words.
fn named(key: &str, word: &str) -> Option<&'static str> {
    let of = |list: &[(&'static str, &'static str)]| {
        let found = list.iter().find(|(id, _)| *id == word);
        found.map(|(_, label)| *label)
    };
    match key {
        "defaultRuntimeMode" => of(&MODES),
        "defaultThreadEnvMode" => of(&[
            ("local", Workspace::Checkout.words()),
            ("worktree", Workspace::Worktree.words()),
        ]),
        "worktreeSubmodules" => of(&SUBMODULE_MODES),
        "pullRequestMergeMethod" => of(&MERGE_METHODS),
        "branchNamingMode" => Naming::read(word).map(Naming::label),
        "worktreeKeepWhen" => Keep::read(word).map(Keep::label),
        _ => None,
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
    .unwrap_or_else(|| usual(key))
}

/// What a setting is that is not in the table, on a server that does not name it.
fn usual(key: &str) -> Value {
    match key {
        "enableProviderUpdateChecks"
        | "continueThreadsAfterServerUpdate"
        | "newWorktreesStartFromOrigin"
        | "keepAwakeWhileAgentsWork" => true.into(),
        "autoUpdateProviders" | "enableDeviceSupport" | "enableAgentDeviceAccess" => false.into(),
        "branchNamingMode" => Naming::default().word().into(),
        "branchNamePrefix" => upkeep::PREFIX.into(),
        "speechProjectCustomWords" => json!([]),
        "branchNameInstructions" | "worktreesDirectory" => "".into(),
        "defaultRuntimeMode" => settings::DEFAULT_ACCESS.into(),
        "textGenerationModelSelection" => settings::text_generation_default(),
        _ => Value::Null,
    }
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
