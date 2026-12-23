//! Setting up a project: what it sets instead of the server's settings, and the change that says
//! so. The web app's project scope of `useScopedSettings` and `scopedSettings.ts`, for one server.

pub mod folders;
pub mod icon;
pub mod offered;

use serde_json::{Map, Value, json};

use crate::Call;
use crate::catalog;
use crate::settings;
use crate::wire::{ModelSelection, Project};

/// The name of the folder of threads without a project (`SCRATCH_PROJECT_TITLE`).
pub use crate::starts::NO_PROJECT;

/// What a project sets instead of the server's settings: its entry of `projectSettingsOverrides`.
pub type Entry = Map<String, Value>;

pub const MODEL: &str = "defaultModelSelection";
pub const ACCESS: &str = "defaultRuntimeMode";
pub const WORKSPACE: &str = "defaultThreadEnvMode";
pub const AUTO_PULL: &str = "defaultAutoPull";
pub const BROWSER: &str = "enableAgentBrowserAccess";
pub const MERGE_METHOD: &str = "pullRequestMergeMethod";
pub const SUBMODULES: &str = "worktreeSubmodules";

/// The merge methods the select offers, with the web app's words. `last` is stored as `null`.
pub const MERGE_METHODS: [(&str, &str); 4] = [
    ("last", "Last selected"),
    ("merge", "Merge"),
    ("squash", "Squash and merge"),
    ("rebase", "Rebase and merge"),
];

pub const SUBMODULE_MODES: [(&str, &str); 3] = [
    ("recursive", "Recursive"),
    ("top-level", "Top level only"),
    ("none", "Skip"),
];

#[must_use]
pub fn entry(settings: &Value, project: &str) -> Entry {
    let found = settings["projectSettingsOverrides"][project].as_object();
    found.cloned().unwrap_or_default()
}

/// `entry` with `key` set to `value`, or without it, so that the project follows the server again.
#[must_use]
pub fn with(entry: &Entry, key: &str, value: Option<Value>) -> Entry {
    let mut next = entry.clone();
    match value {
        Some(value) => next.insert(key.to_owned(), value),
        None => next.remove(key),
    };
    next
}

/// The change that sets a model, without or with what was chosen in it.
#[must_use]
pub fn model_value(model: &ModelSelection) -> Value {
    catalog::selection(model)
}

/// Saves a project's entry. The server replaces it whole; an empty one is removed.
#[must_use]
pub fn save(project: &str, entry: &Entry) -> Call {
    let value = if entry.is_empty() {
        Value::Null
    } else {
        Value::Object(entry.clone())
    };
    let patch = json!({"projectSettingsOverrides": {project: value}});
    Call::change(settings::UPDATE, json!({ "patch": patch }))
}

/// What the defaults of a project's page show: what the project sets, else what the server does.
#[derive(Clone, Debug, PartialEq)]
pub struct Defaults {
    /// None where no provider has a model.
    pub model: Option<ModelSelection>,
    pub access: String,
    /// `local` or `worktree`.
    pub workspace: String,
    pub auto_pull: bool,
    pub browser: bool,
    /// `last`, `merge`, `squash` or `rebase`.
    pub merge_method: String,
    pub submodules: String,
}

/// `server` is what the server's settings say without the project; `whole` is all of them.
#[must_use]
pub fn defaults(server: &settings::Defaults, whole: &Value, own: &Entry) -> Defaults {
    let get = |key: &str| own.get(key).unwrap_or(&whole[key]);
    let word = |key: &str, unset: &str| get(key).as_str().unwrap_or(unset).to_owned();
    // A project's own `null` picks automatically, as the server's `null` does.
    let model = match own.get(MODEL) {
        Some(value) => serde_json::from_value(value.clone()).ok(),
        None => None,
    };
    Defaults {
        model: model.or_else(|| server.effective.clone()),
        access: word(ACCESS, settings::DEFAULT_ACCESS),
        workspace: word(WORKSPACE, "local"),
        auto_pull: *get(AUTO_PULL) == json!(true),
        browser: *get(BROWSER) != json!(false),
        merge_method: word(MERGE_METHOD, "last"),
        submodules: word(SUBMODULES, "recursive"),
    }
}

/// The kinds of file an icon can be (`PROJECT_FAVICON_EXTENSIONS`).
pub const IMAGE_EXTENSIONS: [&str; 9] = [
    "avif", "gif", "icns", "ico", "jpg", "jpeg", "png", "svg", "webp",
];

/// The pictures of the folder that the written words name; with none, those used most.
#[must_use]
pub fn image_search(cwd: &str, query: &str) -> Call {
    let query = crate::browse::cut(query.trim());
    let payload = json!({
        "cwd": cwd, "query": query, "limit": 200, "kind": "file", "imageOnly": true,
    });
    Call::read("projects.searchEntries", payload)
}

/// The paths [`image_search`] answers with, best first.
#[must_use]
pub fn image_files(answer: &Value) -> Vec<String> {
    let entries = answer["entries"].as_array().into_iter().flatten();
    entries
        .filter_map(|one| one["path"].as_str().map(str::to_owned))
        .collect()
}

/// A project of the page's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub project: String,
    pub title: String,
    pub path: String,
    pub archived: bool,
}

/// The projects, by name (`useSettingsProjectGroups`).
#[must_use]
pub fn listed<'a>(projects: impl IntoIterator<Item = &'a Project>) -> Vec<Listed> {
    let mut all: Vec<Listed> = projects
        .into_iter()
        .map(|one| Listed {
            project: one.id.clone(),
            title: one.title.clone(),
            path: one.workspace_root.clone(),
            archived: one.archived,
        })
        .collect();
    all.sort_by_cached_key(|one| (one.title.to_lowercase(), one.title.clone()));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole() -> Value {
        json!({"defaultRuntimeMode": "approval-required", "defaultAutoPull": true,
            "projectSettingsOverrides": {"p": {"defaultThreadEnvMode": "worktree",
                "enableAgentBrowserAccess": false,
                "defaultModelSelection": {"instanceId": "codex", "model": "gpt-6-sol"}}}})
    }

    fn server() -> settings::Defaults {
        settings::Defaults {
            model: None,
            effective: Some(ModelSelection {
                instance_id: "claudeAgent".into(),
                model: "claude-opus-5-5".into(),
                options: Vec::new(),
            }),
            fallback: None,
            access: "approval-required".into(),
            workspace: None,
            from_origin: true,
        }
    }

    #[test]
    fn a_project_shows_its_own_and_the_servers_for_the_rest() {
        let whole = whole();
        let own = defaults(&server(), &whole, &entry(&whole, "p"));
        assert_eq!(own.model.as_ref().map(|one| &*one.model), Some("gpt-6-sol"));
        assert_eq!(own.workspace, "worktree");
        assert!(!own.browser && own.auto_pull);
        assert_eq!(own.access, "approval-required");
        assert_eq!(own.merge_method, "last");
        assert_eq!(own.submodules, "recursive");

        let other = defaults(&server(), &whole, &entry(&whole, "q"));
        let model = other.model.map(|one| one.model);
        assert_eq!(model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(other.workspace, "local");
        assert!(other.browser);
    }

    #[test]
    fn a_change_sends_the_whole_entry_and_an_empty_one_removes_it() {
        let whole = whole();
        let own = entry(&whole, "p");
        let call = save("p", &with(&own, ACCESS, Some(json!("auto"))));
        assert_eq!(call.method, "server.updateSettings");
        let sent = &call.payload["patch"]["projectSettingsOverrides"]["p"];
        assert_eq!(sent["defaultRuntimeMode"], "auto");
        assert_eq!(sent["defaultThreadEnvMode"], "worktree");

        let gone = with(
            &with(&Entry::new(), ACCESS, Some(json!("auto"))),
            ACCESS,
            None,
        );
        let call = save("p", &gone);
        assert_eq!(
            call.payload["patch"]["projectSettingsOverrides"]["p"],
            Value::Null
        );
    }

    #[test]
    fn the_projects_are_listed_by_name() {
        let project = |id: &str, title: &str| Project {
            id: id.into(),
            title: title.into(),
            has_custom_title: false,
            updated_at: String::new(),
            workspace_root: String::new(),
            scripts: Vec::new(),
            repository_identity: None,
            favicon_path: None,
            project_icon: None,
            tracks_folders: false,
            pinned: false,
            archived: false,
            created_at: String::new(),
        };
        let all = [
            project("a", "quay"),
            project("b", "Lamp"),
            project("c", "anchor"),
        ];
        let names: Vec<_> = listed(&all).into_iter().map(|one| one.title).collect();
        assert_eq!(names, ["anchor", "Lamp", "quay"]);
    }
}
