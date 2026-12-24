//! Cleaning up and finding faults: the storage cleanup's rules, its run and its report, the place of
//! worktrees and the names of their branches (`StorageSettings.tsx`, `BranchNamingSettings.tsx`).
//! The words are the web app's, but for those of the question before "Delete now", which the web app
//! does not ask.

use serde::Deserialize;
use serde_json::{Map, Value, json};

pub mod background;
pub mod database;
pub mod diagnostics;
pub mod export;
pub mod telemetry;

use crate::attached::bytes;
use crate::issues::ago;
use crate::settings;
use crate::time::Millis;

/// Runs the cleanup at once and answers with the report. It needs the right to write settings.
pub const RUN: &str = "server.runStorageCleanup";
/// A stream: the last report, `null` before the first, then each new one.
pub const REPORT: &str = "server.getStorageCleanupReport";

pub const PRESETS: [u32; 9] = [1, 3, 7, 14, 30, 60, 90, 180, 365];
pub const MOST_DAYS: u32 = 3650;
/// What the field of a custom age starts with; choosing "Custom" saves nothing.
pub const CUSTOM_DAYS: u32 = 8;

/// A rule that is an age.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    Inactive,
    Settled,
    Artifacts,
    Logs,
}

impl Age {
    /// Its key in `storageCleanup`.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Inactive => "worktreeAfterDays",
            Self::Settled => "worktreeSettledAfterDays",
            Self::Artifacts => "browserArtifactsAfterDays",
            Self::Logs => "logsAfterDays",
        }
    }

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Inactive => "Delete inactive worktrees",
            Self::Settled => "Delete settled worktrees",
            Self::Artifacts => "Delete old browser artifacts",
            Self::Logs => "Delete old rotated logs",
        }
    }

    #[must_use]
    pub fn about(self) -> &'static str {
        match self {
            Self::Inactive => "No thread activity for this long.",
            Self::Settled => {
                "Remove worktrees this many days after their thread settles. Set 0 days to remove \
                 them at the next cleanup. Branches and thread history are kept."
            }
            Self::Artifacts => "Screenshots, recordings and traces from agent browsing.",
            Self::Logs => "Current logs are always kept.",
        }
    }

    /// The fewest days a custom age can have.
    #[must_use]
    pub fn fewest(self) -> u32 {
        u32::from(self != Self::Settled)
    }

    /// The days typed into the field of a custom age, if they are such.
    #[must_use]
    pub fn typed(self, text: &str) -> Option<u32> {
        let days: u32 = text.trim().parse().ok()?;
        (self.fewest()..=MOST_DAYS).contains(&days).then_some(days)
    }
}

/// A rule that is on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Merged,
    Unchanged,
    Deleted,
}

impl Flag {
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Merged => "worktreeOnMerge",
            Self::Unchanged => "worktreeUnchanged",
            Self::Deleted => "worktreeOnDelete",
        }
    }

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Merged => "Delete merged worktrees",
            Self::Unchanged => "Delete unchanged worktrees",
            Self::Deleted => "Delete worktrees with deleted threads",
        }
    }

    #[must_use]
    pub fn about(self) -> &'static str {
        match self {
            Self::Merged => "Once the pull request for the branch is merged.",
            Self::Unchanged => "No commits beyond the default branch.",
            Self::Deleted => "When every thread using the worktree is deleted.",
        }
    }
}

/// What keeps a worktree with local changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keep {
    AnyFiles,
    #[default]
    Uncommitted,
    Tracked,
}

impl Keep {
    pub const ALL: [Self; 3] = [Self::AnyFiles, Self::Uncommitted, Self::Tracked];

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::AnyFiles => "any-local-files",
            Self::Uncommitted => "uncommitted-changes",
            Self::Tracked => "tracked-changes",
        }
    }

    #[must_use]
    pub fn read(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.word() == word)
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::AnyFiles => "Any local files",
            Self::Uncommitted => "Uncommitted changes",
            Self::Tracked => "Edited tracked files",
        }
    }

    #[must_use]
    pub fn about(self) -> &'static str {
        match self {
            Self::AnyFiles => "Includes ignored files, except node_modules.",
            Self::Uncommitted => {
                "Keeps edits and untracked files. Deletes ignored files, including .env."
            }
            Self::Tracked => "Deletes untracked and ignored files, including .env.",
        }
    }

    /// The more of a worktree's files these words let go, the higher.
    fn weakness(self) -> u8 {
        match self {
            Self::AnyFiles => 0,
            Self::Uncommitted => 1,
            Self::Tracked => 2,
        }
    }

    /// What of a worktree's files keeps it, in the question before a run.
    fn keeps(self) -> &'static str {
        match self {
            Self::AnyFiles => {
                "A worktree with any local files is kept, ignored ones too (node_modules does not \
                 count)."
            }
            Self::Uncommitted => {
                "A worktree with edits or untracked files is kept. Of a deleted worktree, ignored \
                 files are deleted too, including .env."
            }
            Self::Tracked => {
                "A worktree with edited tracked files is kept. Of a deleted worktree, untracked and \
                 ignored files are deleted too, including .env."
            }
        }
    }
}

/// The rules in force for every project that has none of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    pub inactive: Option<u32>,
    pub settled: Option<u32>,
    pub merged: bool,
    pub unchanged: bool,
    pub deleted: bool,
    pub keep: Keep,
    pub artifacts: Option<u32>,
    pub logs: Option<u32>,
}

fn days(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|days| u32::try_from(days).ok())
}

/// The rules of one `storageCleanup` or of a policy's `rules`.
fn worktree_rules(rules: &Value) -> Rules {
    Rules {
        inactive: days(&rules[Age::Inactive.key()]),
        settled: days(&rules[Age::Settled.key()]),
        merged: rules[Flag::Merged.key()] == true,
        unchanged: rules[Flag::Unchanged.key()] == true,
        deleted: rules[Flag::Deleted.key()] == true,
        keep: rules["worktreeKeepWhen"]
            .as_str()
            .and_then(Keep::read)
            .unwrap_or_default(),
        artifacts: None,
        logs: None,
    }
}

impl Rules {
    /// `resolveWorktreeCleanup` for no project, with the ages of files beside it. `settings` are the
    /// server's.
    #[must_use]
    pub fn read(settings: &Value) -> Self {
        let storage = &settings["storageCleanup"];
        let policy = &settings["worktreeCleanup"];
        let own = worktree_rules(storage);
        let worktrees = match policy["mode"].as_str() {
            Some("custom") => worktree_rules(&policy["rules"]),
            Some("off") => Rules {
                keep: own.keep,
                ..Rules::default()
            },
            _ => own,
        };
        Self {
            artifacts: days(&storage[Age::Artifacts.key()]),
            logs: days(&storage[Age::Logs.key()]),
            ..worktrees
        }
    }

    #[must_use]
    pub fn age(&self, age: Age) -> Option<u32> {
        match age {
            Age::Inactive => self.inactive,
            Age::Settled => self.settled,
            Age::Artifacts => self.artifacts,
            Age::Logs => self.logs,
        }
    }

    #[must_use]
    pub fn flag(&self, flag: Flag) -> bool {
        match flag {
            Flag::Merged => self.merged,
            Flag::Unchanged => self.unchanged,
            Flag::Deleted => self.deleted,
        }
    }

    /// Whether any rule lets a worktree go.
    fn lets_worktrees_go(&self) -> bool {
        self.inactive.is_some()
            || self.settled.is_some()
            || self.merged
            || self.unchanged
            || self.deleted
    }
}

/// What a project says about the cleanup of its worktrees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The machine's rules.
    #[default]
    Inherit,
    Off,
    Custom,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Inherit, Self::Off, Self::Custom];

    /// `settings` are the server's, as they are.
    #[must_use]
    pub fn of(settings: &Value, project: &str) -> Self {
        let own = &settings["projectSettingsOverrides"][project]["worktreeCleanup"];
        match own["mode"].as_str() {
            Some("off") => Self::Off,
            Some("custom") => Self::Custom,
            _ => Self::Inherit,
        }
    }

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Off => "off",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Inherit => "Inherit",
            Self::Off => "Off",
            Self::Custom => "Custom",
        }
    }

    #[must_use]
    pub fn about(self) -> &'static str {
        match self {
            Self::Inherit => "Use each machine's worktree cleanup settings.",
            Self::Off => "Keep this project's worktrees until you delete them manually.",
            Self::Custom => "Use these rules for this project.",
        }
    }
}

/// The keys of a set of worktree rules.
pub const RULE_KEYS: [&str; 6] = [
    "worktreeKeepWhen",
    "worktreeAfterDays",
    "worktreeSettledAfterDays",
    "worktreeOnMerge",
    "worktreeOnDelete",
    "worktreeUnchanged",
];

/// Whether `key` of `storageCleanup` is a rule of worktrees, which a policy of its own replaces.
#[must_use]
pub fn rule_of_worktrees(key: &str) -> bool {
    RULE_KEYS.contains(&key)
}

/// `resolveWorktreeCleanup` as the server takes it: the worktree rules that hold, as one object.
/// `settings` are those of the scope (`preferences::effective`).
#[must_use]
pub fn worktree_policy(settings: &Value) -> Map<String, Value> {
    let storage = &settings["storageCleanup"];
    let policy = &settings["worktreeCleanup"];
    let from = match policy["mode"].as_str() {
        Some("custom") => &policy["rules"],
        _ => storage,
    };
    let off = policy["mode"] == "off";
    RULE_KEYS
        .into_iter()
        .filter_map(|key| {
            let value = match key {
                "worktreeAfterDays" | "worktreeSettledAfterDays" if off => Value::Null,
                "worktreeOnMerge" | "worktreeOnDelete" | "worktreeUnchanged" if off => false.into(),
                _ => from.get(key)?.clone(),
            };
            Some((key.to_owned(), value))
        })
        .collect()
}

/// The rules of the projects that do not go by the machine's and that let worktrees go
/// (`rules_for` in talia-storage). A project's `null` is the stored `storageCleanup`, whatever the
/// machine's policy says.
fn project_rules(settings: &Value) -> Vec<Rules> {
    let machine = Rules::read(settings);
    let machine = Rules {
        artifacts: None,
        logs: None,
        ..machine
    };
    let projects = settings["projectSettingsOverrides"].as_object();
    projects
        .into_iter()
        .flat_map(Map::values)
        .filter_map(|own| {
            let policy = own.as_object()?.get("worktreeCleanup")?;
            let rules = match policy["mode"].as_str() {
                _ if policy.is_null() => worktree_rules(&settings["storageCleanup"]),
                Some("custom") => worktree_rules(&policy["rules"]),
                _ => return None,
            };
            let differs = policy["mode"] == "custom" || rules != machine;
            (differs && rules.lets_worktrees_go()).then_some(rules)
        })
        .collect()
}

/// Whether "Delete now" has anything to go by.
#[must_use]
pub fn any_rule(settings: &Value) -> bool {
    let rules = Rules::read(settings);
    rules.lets_worktrees_go()
        || rules.artifacts.is_some()
        || rules.logs.is_some()
        || !project_rules(settings).is_empty()
}

/// The payload that sets one key of `storageCleanup`.
#[must_use]
pub fn storage(key: &str, value: Value) -> Value {
    let mut one = Map::new();
    one.insert(key.to_owned(), value);
    settings::patch("storageCleanup", Value::Object(one))
}

/// `After 1 day`, `After 7 days`.
#[must_use]
pub fn after(days: u32) -> String {
    match days {
        1 => "After 1 day".to_owned(),
        days => format!("After {days} days"),
    }
}

fn lower_first(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().into_iter().flat_map(char::to_lowercase);
    first.chain(letters).collect()
}

/// What "Delete now" asks: what goes, and what stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub goes: Vec<String>,
    pub stays: Vec<String>,
}

fn older(days: u32) -> String {
    match days {
        1 => "older than 1 day".to_owned(),
        days => format!("older than {days} days"),
    }
}

#[must_use]
pub fn question(settings: &Value) -> Question {
    let rules = Rules::read(settings);
    let mut goes = Vec::new();
    if rules.merged {
        goes.push("Worktrees whose pull request is merged".to_owned());
    }
    if rules.unchanged {
        goes.push(
            "Worktrees of settled or archived threads with no commits beyond the default branch"
                .to_owned(),
        );
    }
    if rules.deleted {
        goes.push("Worktrees whose threads are all deleted".to_owned());
    }
    if let Some(days) = rules.inactive {
        goes.push(format!(
            "Worktrees with no thread activity for more than {days} {}",
            if days == 1 { "day" } else { "days" }
        ));
    }
    if let Some(days) = rules.settled {
        goes.push(match days {
            0 => "Worktrees of settled threads".to_owned(),
            1 => "Worktrees 1 day after their thread settled".to_owned(),
            days => format!("Worktrees {days} days after their thread settled"),
        });
    }
    let projects = project_rules(settings);
    if !projects.is_empty() {
        goes.push("In projects with rules of their own: what those rules name".to_owned());
    }
    let machine = rules.lets_worktrees_go();
    let worktrees = machine || !projects.is_empty();
    if let Some(days) = rules.artifacts {
        goes.push(format!("Browser artifacts {}", older(days)));
    }
    if let Some(days) = rules.logs {
        goes.push(format!("Rotated logs {}", older(days)));
    }
    // No rule is about these, so every run does it.
    goes.push("Undo snapshots of threads deleted long ago".to_owned());
    let mut stays = Vec::new();
    if worktrees {
        stays.push("Branches and thread history are kept.".to_owned());
        // What the machine's sentence promises does not hold for a project that keeps less.
        let weakest = projects
            .iter()
            .map(|own| own.keep)
            .max_by_key(|keep| keep.weakness());
        let weaker =
            weakest.filter(|weakest| !machine || weakest.weakness() > rules.keep.weakness());
        match weaker {
            None => stays.push(rules.keep.keeps().to_owned()),
            Some(weakest) if !machine => stays.push(format!(
                "In projects with rules of their own, at the least: {}",
                lower_first(weakest.keeps())
            )),
            Some(weakest) => {
                stays.push(format!(
                    "In projects that go by this machine's rules: {}",
                    lower_first(rules.keep.keeps())
                ));
                stays.push(format!(
                    "Projects with rules of their own may keep less. At the least there: {}",
                    lower_first(weakest.keeps())
                ));
            }
        }
    } else {
        stays.push("No worktree is deleted.".to_owned());
    }
    stays.push("Current logs are kept.".to_owned());
    Question { goes, stays }
}

/// One thing the last run removed, kept or could not remove.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// `worktree`, `browser-artifacts` or `logs`.
    pub kind: String,
    /// `removed`, `kept` or `failed`.
    pub outcome: String,
    pub reason: String,
    pub path: Option<String>,
    pub project_path: Option<String>,
    pub thread_id: Option<String>,
    pub thread_title: Option<String>,
    pub bytes: Option<u64>,
    pub files: Option<u64>,
}

impl Entry {
    #[must_use]
    pub fn name(&self) -> &str {
        match self.kind.as_str() {
            "worktree" => {
                let path = self.path.as_deref();
                let folder = path.and_then(|path| {
                    if self.thread_id.is_none() {
                        return Some(path);
                    }
                    path.split(['/', '\\']).rfind(|part| !part.is_empty())
                });
                folder.unwrap_or("Worktrees")
            }
            "logs" => "Rotated logs",
            _ => "Browser artifacts",
        }
    }

    /// The count of files and the size, of what went or could go.
    #[must_use]
    pub fn figures(&self) -> Vec<String> {
        if !(self.outcome == "removed" || self.outcome == "kept" && self.bytes.is_some()) {
            return Vec::new();
        }
        let files = self.files.filter(|_| self.kind != "worktree");
        let files = files.map(|files| match files {
            1 => "1 file".to_owned(),
            files => format!("{files} files"),
        });
        files.into_iter().chain(self.bytes.map(bytes)).collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Counts {
    pub removed: u64,
    pub kept: u64,
    pub failed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub finished_at: String,
    pub entries: Vec<Entry>,
    pub counts: Counts,
    #[serde(default)]
    pub omitted_count: u64,
    #[serde(default)]
    pub bytes_freed: u64,
}

impl Report {
    /// None for `null`, before the first run.
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        Self::deserialize(value).ok()
    }

    /// The summary of the folded list.
    #[must_use]
    pub fn counts_words(&self) -> String {
        let Counts {
            removed,
            kept,
            failed,
        } = self.counts;
        match failed {
            0 => format!("{removed} removed, {kept} kept"),
            failed => format!("{removed} removed, {kept} kept, {failed} failed"),
        }
    }

    #[must_use]
    pub fn words(&self, now: Millis) -> String {
        let when = ago(&self.finished_at, now);
        let freed = bytes(self.bytes_freed);
        let base = format!("Last run {when}. {freed} recovered.");
        match self.counts.failed {
            0 => base,
            1 => format!("{base} 1 item couldn't be removed."),
            failed => format!("{base} {failed} items couldn't be removed."),
        }
    }

    /// Why the first of what could not be removed was not.
    #[must_use]
    pub fn first_failure(&self) -> Option<&str> {
        let failed = self.entries.iter().find(|one| one.outcome == "failed");
        failed.map(|one| one.reason.as_str())
    }

    #[must_use]
    pub fn omitted_words(&self) -> Option<String> {
        match self.omitted_count {
            0 => None,
            1 => Some("1 more result.".to_owned()),
            count => Some(format!("{count} more results.")),
        }
    }
}

/// How new worktree branches are named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Naming {
    #[default]
    Static,
    Semantic,
    Custom,
}

/// The prefix of a server that was never asked for another.
pub const PREFIX: &str = "t3";

impl Naming {
    pub const ALL: [Self; 3] = [Self::Static, Self::Semantic, Self::Custom];

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Semantic => "semantic",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub fn read(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.word() == word)
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Static => "Static prefix",
            Self::Semantic => "Semantic prefix",
            Self::Custom => "Custom instructions",
        }
    }
}

/// Whether the session holds `scope` (`sessionGrantsScope`); `parent` is what gave it on a server
/// without `permissions`.
#[must_use]
pub fn grants(session: &Value, scope: &str, parent: &str) -> bool {
    let holds = |key: &str, scope: &str| {
        let list = session[key].as_array();
        list.is_some_and(|list| list.iter().any(|one| one == scope))
    };
    if session["authenticated"] != true {
        return false;
    }
    if session["permissions"].is_array() {
        return holds("permissions", scope);
    }
    holds("scopes", scope)
        || (session["auth"]["serverUpdateScope"].is_null() && holds("scopes", parent))
}

/// Whether the session may run the cleanup and change the settings.
#[must_use]
pub fn may_run(session: &Value) -> bool {
    grants(session, "settings:write", "orchestration:operate")
}

/// The payload of [`RUN`] and of [`REPORT`].
#[must_use]
pub fn nothing() -> Value {
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(storage: Value) -> Value {
        json!({ "storageCleanup": storage })
    }

    #[test]
    fn the_rules_in_force_are_the_policy_s_if_there_is_one() {
        let mut all = settings(json!({
            "worktreeOnMerge": true, "worktreeKeepWhen": "tracked-changes", "logsAfterDays": 30,
        }));
        let rules = Rules::read(&all);
        assert!(rules.merged && rules.keep == Keep::Tracked && rules.logs == Some(30));
        all["worktreeCleanup"] = json!({"mode": "off"});
        let rules = Rules::read(&all);
        assert!(!rules.merged && rules.keep == Keep::Tracked && rules.logs == Some(30));
        all["worktreeCleanup"] =
            json!({"mode": "custom", "rules": {"worktreeSettledAfterDays": 0}});
        let rules = Rules::read(&all);
        assert!(!rules.merged && rules.settled == Some(0) && rules.logs == Some(30));
    }

    #[test]
    fn a_run_has_something_to_go_by_only_with_a_rule() {
        assert!(!any_rule(&settings(
            json!({"worktreeKeepWhen": "any-local-files"})
        )));
        assert!(any_rule(&settings(json!({"browserArtifactsAfterDays": 7}))));
        let own = json!({"projectSettingsOverrides": {"p": {"worktreeCleanup":
            {"mode": "custom", "rules": {"worktreeUnchanged": true}}}}});
        assert!(any_rule(&own));
    }

    #[test]
    fn a_custom_age_is_whole_days_within_bounds() {
        assert_eq!(Age::Inactive.typed(" 45 "), Some(45));
        assert_eq!(Age::Inactive.typed("0"), None);
        assert_eq!(Age::Settled.typed("0"), Some(0));
        for wrong in ["", "1.5", "-1", "3651", "seven"] {
            assert_eq!(Age::Logs.typed(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_question_names_what_goes_and_what_stays() {
        let asked = question(&settings(json!({
            "worktreeOnDelete": true, "worktreeAfterDays": 1, "logsAfterDays": 14,
        })));
        assert_eq!(
            asked.goes,
            [
                "Worktrees whose threads are all deleted",
                "Worktrees with no thread activity for more than 1 day",
                "Rotated logs older than 14 days",
                "Undo snapshots of threads deleted long ago",
            ]
        );
        assert_eq!(asked.stays.len(), 3);
        assert!(asked.stays[1].contains("untracked files is kept"));
        let files = question(&settings(json!({"logsAfterDays": 1})));
        assert_eq!(
            files.stays,
            ["No worktree is deleted.", "Current logs are kept."]
        );
    }

    #[test]
    fn review_what_is_kept_holds_for_projects_with_rules_of_their_own() {
        let mut all = settings(json!({
            "worktreeOnMerge": true, "worktreeKeepWhen": "any-local-files",
        }));
        all["projectSettingsOverrides"] = json!({"p": {"worktreeCleanup": {"mode": "custom",
            "rules": {"worktreeOnMerge": true, "worktreeKeepWhen": "uncommitted-changes"}}}});
        let stays = question(&all).stays.join("\n");
        // In that project ignored files such as .env go.
        assert!(
            stays.contains(".env") || stays.contains("project"),
            "{stays}"
        );
    }

    #[test]
    fn review_a_project_that_goes_by_the_machine_s_rules_is_not_said_to_be_safe() {
        // `rules_for` in talia-storage: a `null` of the project is `storageCleanup`'s rules.
        let all = json!({
            "storageCleanup": {"worktreeOnMerge": true, "logsAfterDays": 7},
            "worktreeCleanup": {"mode": "off"},
            "projectSettingsOverrides": {"p": {"worktreeCleanup": null}},
        });
        let stays = question(&all).stays;
        assert!(
            !stays.contains(&"No worktree is deleted.".to_owned()),
            "{stays:?}"
        );
    }

    #[test]
    fn a_report_says_what_the_run_did() {
        let report = Report::read(&json!({
            "trigger": "manual", "startedAt": "2026-12-23T10:00:00.000Z",
            "finishedAt": "2026-12-23T10:00:01.000Z", "omittedCount": 2, "bytesFreed": 2048,
            "counts": {"removed": 1, "kept": 1, "failed": 1},
            "entries": [
                {"kind": "worktree", "outcome": "removed", "reason": "inactive for 9 days",
                 "path": "/w/repo/feature", "threadId": "t", "threadTitle": "Fix", "bytes": 2048,
                 "files": 3, "projectPath": "/repo"},
                {"kind": "logs", "outcome": "failed", "reason": "denied", "path": null,
                 "threadId": null, "threadTitle": null},
                {"kind": "browser-artifacts", "outcome": "kept", "reason": "no expired files",
                 "path": null, "threadId": null, "threadTitle": null},
            ],
        }))
        .unwrap();
        assert_eq!(report.counts_words(), "1 removed, 1 kept, 1 failed");
        let now = crate::time::millis("2026-12-23T10:05:01.000Z").unwrap();
        assert_eq!(
            report.words(now),
            "Last run 5m ago. 2.00 KB recovered. 1 item couldn't be removed."
        );
        let names: Vec<&str> = report.entries.iter().map(Entry::name).collect();
        assert_eq!(names, ["feature", "Rotated logs", "Browser artifacts"]);
        assert_eq!(report.entries[0].figures(), ["2.00 KB"]);
        assert!(report.entries[2].figures().is_empty());
        assert_eq!(report.first_failure(), Some("denied"));
        assert_eq!(report.omitted_words().as_deref(), Some("2 more results."));
        assert_eq!(Report::read(&Value::Null), None);
    }

    #[test]
    fn only_a_session_that_writes_settings_may_run() {
        let session = |extra: Value| {
            let mut session = json!({"authenticated": true});
            session
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            session
        };
        assert!(may_run(&session(
            json!({"permissions": ["settings:write"]})
        )));
        assert!(!may_run(&session(
            json!({"permissions": [], "scopes": ["settings:write"]})
        )));
        assert!(may_run(&session(
            json!({"scopes": ["orchestration:operate"]})
        )));
        assert!(!may_run(&session(json!({
            "scopes": ["orchestration:operate"], "auth": {"serverUpdateScope": "x"},
        }))));
        assert!(!may_run(&json!({"authenticated": false})));
    }

    #[test]
    fn a_projects_rules_start_from_those_that_hold() {
        let mut settings = json!({"storageCleanup": {"worktreeKeepWhen": "any-local-files",
            "worktreeAfterDays": 30, "worktreeSettledAfterDays": null, "worktreeOnMerge": true,
            "worktreeOnDelete": false, "worktreeUnchanged": false, "logsAfterDays": 7},
            "worktreeCleanup": null});
        let held = worktree_policy(&settings);
        assert_eq!(held.len(), 6);
        assert_eq!(held["worktreeAfterDays"], 30);
        assert_eq!(held["worktreeOnMerge"], true);
        assert_eq!(Mode::of(&settings, "p"), Mode::Inherit);

        settings["worktreeCleanup"] = json!({"mode": "off"});
        let held = worktree_policy(&settings);
        assert_eq!(held["worktreeAfterDays"], Value::Null);
        assert_eq!(held["worktreeOnMerge"], false);
        assert_eq!(held["worktreeKeepWhen"], "any-local-files");

        settings["projectSettingsOverrides"] = json!({"p": {"worktreeCleanup":
            {"mode": "custom", "rules": {"worktreeAfterDays": 3}}}});
        assert_eq!(Mode::of(&settings, "p"), Mode::Custom);
        settings["worktreeCleanup"] =
            settings["projectSettingsOverrides"]["p"]["worktreeCleanup"].clone();
        assert_eq!(worktree_policy(&settings)["worktreeAfterDays"], 3);
    }
}
