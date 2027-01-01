//! What the user does to threads as a whole: starting one, with what the server's settings say a
//! new one starts with. The web app's `useHandleNewThread`, `useComposerSend` and
//! `projectSettings.ts`, as far as this app has their choices.

pub mod actions;
pub mod delete;
pub mod outbox;
pub mod setup;
pub mod snooze;
pub mod visit;

use serde_json::{Map, Value, json};

use crate::attached::words;
use crate::places::files::{self, File};
use crate::project_accounts;
use crate::send::{Picture, upload};
use crate::shell::{self, Access, ShellView, ThreadRow, ThreadState};
use crate::spread;
use crate::thread_title;
use crate::time::Millis;
use crate::wire::{ModelSelection, Project, Thread};

/// The longest title a first message makes (`truncate`).
const TITLE: usize = 50;

/// The words the web app has for a thread nothing names.
pub const NEW_THREAD: &str = "New thread";

/// Where a new thread works (`resolveEnvModeLabel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Checkout,
    Worktree,
}

impl Mode {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Checkout => "Current checkout",
            Self::Worktree => "New worktree",
        }
    }

    fn read(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "local" => Some(Self::Checkout),
            "worktree" => Some(Self::Worktree),
            _ => None,
        }
    }
}

/// What a new thread of one project starts with.
#[derive(Clone, Debug, PartialEq)]
pub struct Defaults {
    pub mode: Mode,
    /// A new worktree starts from the remote's branch.
    pub from_origin: bool,
    pub access: String,
    /// The model that is configured for the project; else the caller's.
    pub model: Option<ModelSelection>,
    /// The model when nothing else says one: the first ready provider's default.
    pub first_model: Option<ModelSelection>,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            mode: Mode::Checkout,
            from_origin: true,
            access: "full-access".to_owned(),
            model: None,
            first_model: None,
        }
    }
}

/// The settings of one project: the server's, with what the project sets instead.
struct Settings<'a> {
    server: &'a Value,
    project: &'a Value,
}

impl Settings<'_> {
    fn get(&self, key: &str) -> &Value {
        match &self.project[key] {
            Value::Null => &self.server[key],
            own => own,
        }
    }
}

/// Reads the answer of `server.getConfig` for a new thread of `project`, whose folder is `root`
/// and which has threads or not (`resolveNewThreadEnvMode`). The project's `t3.json` is not asked.
#[must_use]
pub fn defaults(config: &Value, project: &str, root: &str, has_threads: bool) -> Defaults {
    let server = &config["settings"];
    let settings = Settings {
        server,
        project: &server["projectSettingsOverrides"][project],
    };
    let mut mode = Mode::read(settings.get("defaultThreadEnvMode")).unwrap_or_default();
    // A project made by name only stays in its folder until it has a thread.
    let own = !settings.project["defaultThreadEnvMode"].is_null();
    let new_root = config["newProjectsRoot"].as_str();
    if !has_threads && !own && new_root.is_some_and(|new_root| is_child(new_root, root)) {
        mode = Mode::Checkout;
    }
    let access = settings.get("defaultRuntimeMode").as_str();
    Defaults {
        mode,
        from_origin: *settings.get("newWorktreesStartFromOrigin") != json!(false),
        access: access.unwrap_or("full-access").to_owned(),
        model: configured_model(config, project),
        first_model: first_model(config, |one| spread::on(config, project, one))
            .or_else(|| first_model(config, |_| true)),
    }
}

/// The model that is configured for a project, as its page in the settings names it.
#[must_use]
pub fn configured_model(config: &Value, project: &str) -> Option<ModelSelection> {
    let model = project_accounts::default_model(&config["settings"], project);
    serde_json::from_value(model.clone()).ok()
}

/// Whether `folder` is directly inside `root`.
fn is_child(root: &str, folder: &str) -> bool {
    let root = root.trim_end_matches('/');
    let rest = folder.trim_end_matches('/').strip_prefix(root);
    let rest = rest.and_then(|rest| rest.strip_prefix('/'));
    rest.is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}

/// Whether nothing is known to be wrong with a provider and its sign-in.
pub(crate) fn is_healthy(provider: &Value) -> bool {
    provider["status"] != json!("error") && provider["auth"]["status"] != json!("unauthenticated")
}

/// Whether the program of a provider is there.
pub(crate) fn is_installed(provider: &Value) -> bool {
    provider["installed"] != json!(false)
}

/// Whether a provider is there and not turned off.
pub(crate) fn is_usable(provider: &Value) -> bool {
    provider["enabled"] != json!(false)
        && is_installed(provider)
        && provider["availability"] != json!("unavailable")
}

/// `resolveProjectDefaultProviderModelSelection`: the first provider that can work, and its
/// default model. `takes`: which providers may be it at all.
pub(crate) fn first_model(
    config: &Value,
    takes: impl Fn(&Value) -> bool,
) -> Option<ModelSelection> {
    let providers = config["providers"].as_array()?;
    let usable = |provider: &&Value| takes(provider) && is_usable(provider);
    let provider = { providers.iter() }
        .filter(usable)
        .find(|provider| is_healthy(provider))
        .or_else(|| providers.iter().find(usable))?;
    let models = provider["models"].as_array()?;
    let built_in = |model: &&Value| model["isCustom"] != json!(true);
    let model = { models.iter() }
        .find(|model| built_in(model) && model["isDefault"] == json!(true))
        .or_else(|| models.iter().find(built_in))
        .or_else(|| models.first())?;
    Some(ModelSelection {
        instance_id: provider["instanceId"].as_str()?.to_owned(),
        model: model["slug"].as_str()?.to_owned(),
        options: Vec::new(),
    })
}

/// One ref of a project's folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    pub current: bool,
    pub is_default: bool,
    pub remote: bool,
    /// It is checked out in a folder of its own.
    pub worktree: Option<String>,
    /// The remote of a remote ref.
    pub remote_name: Option<String>,
    /// When its last commit was made, in seconds.
    pub committed: Option<i64>,
}

/// The answer of `vcs.listRefs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refs {
    pub is_repo: bool,
    pub refs: Vec<Ref>,
    /// How many there are in all, of which `refs` are the first.
    pub total: u64,
    /// Where the next page begins.
    pub next_cursor: Option<u64>,
}

impl Refs {
    #[must_use]
    pub fn read(answer: &Value) -> Self {
        let refs = answer["refs"].as_array().map_or(&[][..], Vec::as_slice);
        let refs = refs.iter().filter_map(|one| {
            Some(Ref {
                name: one["name"].as_str()?.to_owned(),
                current: one["current"] == json!(true),
                is_default: one["isDefault"] == json!(true),
                remote: one["isRemote"] == json!(true),
                worktree: one["worktreePath"].as_str().map(str::to_owned),
                remote_name: one["remoteName"].as_str().map(str::to_owned),
                committed: one["lastCommitAt"].as_i64(),
            })
        });
        let refs: Vec<Ref> = refs.collect();
        Self {
            is_repo: answer["isRepo"] != json!(false),
            total: answer["totalCount"].as_u64().unwrap_or(refs.len() as u64),
            next_cursor: answer["nextCursor"].as_u64(),
            refs,
        }
    }

    /// The base a new worktree gets when none was chosen (`resolveDefaultWorktreeBaseBranch`).
    #[must_use]
    pub fn default_base(&self) -> Option<&Ref> {
        let default = self.refs.iter().find(|one| one.is_default);
        default.or_else(|| self.current())
    }

    #[must_use]
    pub fn current(&self) -> Option<&Ref> {
        self.refs.iter().find(|one| one.current)
    }

    #[must_use]
    pub fn named(&self, name: &str) -> Option<&Ref> {
        self.refs.iter().find(|one| one.name == name)
    }
}

/// What the branch button says (`resolveBranchTriggerLabel`).
#[must_use]
pub fn branch_words(mode: Mode, branch: Option<&Ref>, from_origin: bool) -> String {
    let Some(branch) = branch else {
        return "Select ref".to_owned();
    };
    let name = &branch.name;
    match mode {
        Mode::Checkout => name.clone(),
        Mode::Worktree if from_origin && !branch.remote => format!("From {name} (remote)"),
        Mode::Worktree => format!("From {name}"),
    }
}

/// The folder a launch works in (`workspaceStrategy`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Workspace {
    /// The project's folder, on this branch if one was chosen.
    Checkout { branch: Option<String> },
    /// A worktree that already has the branch checked out.
    Existing {
        path: String,
        branch: Option<String>,
    },
    /// A new worktree from `base`.
    Worktree { base: String, from_origin: bool },
    /// New worktrees for the repositories of a project of several.
    Tracked {
        /// What the project folder's own starts from; none for a folder that is no repository.
        base: Option<String>,
        /// For such a folder, the branch a repository starts from where it has it.
        plain_base: Option<String>,
        from_origin: bool,
        /// What the user chose; none leaves it to the server.
        repositories: Option<Vec<String>>,
    },
}

impl Workspace {
    pub(crate) fn wire(&self) -> Value {
        let mut value = match self {
            Self::Checkout { .. } => json!({"type": "root"}),
            Self::Existing { path, .. } => {
                json!({"type": "existing_worktree", "worktreePath": path})
            }
            Self::Worktree { base, .. } => json!({"type": "worktree", "baseRef": base}),
            Self::Tracked {
                base,
                plain_base,
                repositories,
                ..
            } => {
                let mut value = json!({"type": "worktree"});
                if let Some(base) = base {
                    value["baseRef"] = base.as_str().into();
                }
                if let Some(base) = plain_base {
                    value["plainProjectBaseRef"] = base.as_str().into();
                }
                if let Some(paths) = repositories {
                    let paths = paths.iter().map(|path| json!({"path": path}));
                    value["repositories"] = Value::Array(paths.collect());
                }
                value
            }
        };
        match self {
            Self::Checkout { branch } | Self::Existing { branch, .. } => {
                if let Some(branch) = branch {
                    value["branch"] = branch.as_str().into();
                }
            }
            Self::Worktree { from_origin, .. } | Self::Tracked { from_origin, .. } => {
                if *from_origin {
                    value["startFromOrigin"] = true.into();
                }
            }
        }
        value
    }
}

/// Whether an agent may do more with `mode` than with `ceiling` (`isRuntimeModeAbove`). One that
/// is not known counts as the widest.
#[must_use]
pub fn is_access_above(mode: &str, ceiling: &str) -> bool {
    let rank = |mode| match mode {
        "approval-required" => 0,
        "auto-accept-edits" => 1,
        "auto" => 2,
        _ => 3,
    };
    rank(mode) > rank(ceiling)
}

/// A new thread with its first message.
#[derive(Clone, Debug)]
pub struct Launch {
    pub thread: String,
    /// The message's id.
    pub message: String,
    pub project: String,
    pub text: String,
    pub model: ModelSelection,
    pub access: String,
    pub workspace: Workspace,
    pub pictures: Vec<Picture>,
    /// Files that are not pictures, which the server has by now.
    pub files: Vec<File>,
    /// The records that the words point at with their links.
    pub context: Option<Value>,
    /// The group it starts in.
    pub group: Option<crate::thread_groups::Group>,
    /// The thread is there already and has no message yet (`reuseExistingThread`).
    pub reuse: bool,
}

impl Launch {
    /// The payload of `orchestration.launchThread`, with the pictures as
    /// `assets.persistChatAttachments` answered them.
    #[must_use]
    pub fn payload(&self, command: &str, title: &str, attachments: Value) -> Value {
        let (pictures, files) = (&self.pictures, &self.files);
        let context = words::bound(self.context.clone(), pictures, &attachments, files);
        let mut payload = json!({
            "commandId": command,
            "creationSource": "web",
            "threadId": self.thread,
            "projectId": self.project,
            "title": title,
            "generateTitle": true,
            "modelSelection": crate::catalog::selection(&self.model),
            "runtimeMode": self.access,
            "interactionMode": "default",
            "workspaceStrategy": self.workspace.wire(),
            "initialMessage": {
                "messageId": self.message,
                "text": words::text(&self.text, pictures, files),
                "attachments": files::with(attachments, files),
            },
        });
        if let Some(context) = context {
            payload["initialMessage"]["context"] = context;
        }
        if let Some(group) = &self.group {
            payload["group"] = json!(group);
        }
        if self.reuse {
            payload["reuseExistingThread"] = true.into();
        }
        payload
    }
}

/// The payload of `assets.persistChatAttachments` for the first message of a new thread.
#[must_use]
pub fn persist(thread: &str, message: &str, pictures: &[Picture]) -> Value {
    let pictures: Vec<Value> = pictures.iter().map(upload).collect();
    json!({"threadId": thread, "messageId": message, "attachments": pictures})
}

/// A thread that is being written, as the message field and its lists read one.
#[must_use]
pub fn draft_row(id: &str, project: &Project, model: ModelSelection, access: &str) -> ThreadRow {
    let mut row = ThreadRow::sample(id, NEW_THREAD, &project.title, ThreadState::Idle, 0);
    row.model.clone_from(&model.model);
    row.provider.clone_from(&model.instance_id);
    row.selection = model;
    row.access = match access {
        "full-access" => Access::Full,
        "auto" => Access::Auto,
        "auto-accept-edits" => Access::Edits,
        _ => Access::Supervised,
    };
    row.branch = None;
    row.cwd.clone_from(&project.workspace_root);
    row.root.clone_from(&project.workspace_root);
    row.project_id.clone_from(&project.id);
    row
}

/// The row of a new thread whose first message is sent, as the server's list has it once the thread
/// is made, and before it says so. It is newer than all that the server has done in `shell`, as the
/// server's own will be: by this clock it may be older than what was just begun or taken back there.
#[must_use]
pub fn started_row(
    draft: &ThreadRow,
    model: &ModelSelection,
    access: &str,
    shell: &ShellView,
    now: Millis,
) -> ThreadRow {
    let newest = shell.threads.iter().map(|row| row.stirred).max();
    let at = newest.map_or(now, |newest| now.max(newest + 1));
    let said =
        jiff::Timestamp::from_millisecond(at).map_or_else(|_| String::new(), |at| at.to_string());
    let thread = Thread {
        id: draft.id.clone(),
        project_id: draft.project_id.clone(),
        title: draft.title.clone(),
        // What the server says of every new thread first, with a worktree or without one.
        status: "preparing".to_owned(),
        model_selection: model.clone(),
        runtime_mode: access.to_owned(),
        latest_run_id: Some(format!("starting:{}", draft.id)),
        latest_run_requested_at: Some(said.clone()),
        latest_user_message_at: Some(said.clone()),
        latest_user_authored_message_at: Some(Some(said.clone())),
        activity_run_started_at: Some(Some(said.clone())),
        last_visited_at: Some(said.clone()),
        created_at: said.clone(),
        updated_at: said,
        group: draft.group.as_deref().map(|member| member.group.clone()),
        ..Thread::default()
    };
    shell::row(&thread, &shell.projects)
}

/// The title until the server has written one (`deriveThreadTitleSeed`).
#[must_use]
pub fn title(text: &str, pictures: usize) -> String {
    let (text, among) = thread_title::words(text);
    if text.is_empty() {
        return match if among > 0 { among } else { pictures } {
            0 => NEW_THREAD,
            1 => "Attached image",
            _ => "Attached images",
        }
        .to_owned();
    }
    match text.char_indices().nth(TITLE) {
        Some((end, _)) => format!("{}...", text[..end].trim_end()),
        None => text,
    }
}

/// The payload of `subscribeWorktreeSetup`: how far the folder of a new thread is.
#[must_use]
pub fn follow_setup(thread: &str) -> Value {
    let mut payload = Map::new();
    payload.insert("threadId".into(), thread.into());
    payload.insert("includeProjectCheck".into(), true.into());
    payload.into()
}

/// The payload of `worktreeSetup.cancel`.
#[must_use]
pub fn cancel_setup(thread: &str) -> Value {
    json!({"threadId": thread})
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn selection() -> ModelSelection {
        ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "claude-opus-5-5".into(),
            options: Vec::new(),
        }
    }

    /// The server's clock goes ahead of this one, and a thread was just taken back there.
    #[test]
    fn a_thread_that_is_started_stands_above_what_the_server_has_just_done() {
        let project: Project = serde_json::from_value(json!({
            "id": "p", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse",
        }))
        .expect("a project");
        let mut back = ThreadRow::sample("back", "Back", "Lighthouse", ThreadState::Idle, 1_000);
        back.stirred = 90_000;
        back.made_sort = shell::order::implied(90_000);
        let shell = ShellView {
            projects: vec![Arc::new(project.clone())],
            threads: vec![Arc::new(back)],
            ..ShellView::default()
        };
        let draft = draft_row("new", &project, selection(), "full-access");
        let row = started_row(&draft, &selection(), "full-access", &shell, 30_000);
        let list = vec![Arc::clone(&shell.threads[0]), Arc::new(row)];
        let order = shell::without_shelf(list);
        let order: Vec<&str> = order.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(order, ["new", "back"]);
    }

    #[test]
    fn a_title_is_the_first_fifty_letters_of_the_message() {
        assert_eq!(title("  Fix the\n\n lamp ", 0), "Fix the lamp");
        assert_eq!(title("", 0), "New thread");
        assert_eq!(title("", 1), "Attached image");
        assert_eq!(title("", 2), "Attached images");
        let long = "Make the harbour map zoom to the keeper's cottage when asked";
        assert_eq!(
            title(long, 0),
            "Make the harbour map zoom to the keeper's cottage..."
        );
        assert_eq!(title(&"é".repeat(60), 0), format!("{}...", "é".repeat(50)));
    }

    #[test]
    fn a_new_thread_starts_with_the_projects_settings_over_the_servers() {
        let config = json!({
            "newProjectsRoot": "/home/u/new",
            "providers": [
                {"instanceId": "codex", "enabled": false,
                 "models": [{"slug": "a"}]},
                {"instanceId": "broken", "status": "error", "models": [{"slug": "b"}]},
                {"instanceId": "claudeAgent", "status": "ready", "models": [
                    {"slug": "mine", "isCustom": true},
                    {"slug": "claude-sonnet-5-5"},
                    {"slug": "claude-opus-5-5", "isDefault": true}]},
            ],
            "settings": {
                "defaultThreadEnvMode": "worktree",
                "newWorktreesStartFromOrigin": true,
                "defaultRuntimeMode": "approval-required",
                "projectSettingsOverrides": {"two": {
                    "defaultThreadEnvMode": "local",
                    "newWorktreesStartFromOrigin": false,
                    "defaultModelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
                }},
            },
        });
        let one = defaults(&config, "one", "/home/u/code/one", false);
        assert_eq!(one.mode, Mode::Worktree);
        assert!(one.from_origin);
        assert_eq!(one.access, "approval-required");
        assert_eq!(one.model, None);
        assert_eq!(one.first_model, Some(selection()));
        let two = defaults(&config, "two", "/home/u/code/two", true);
        assert_eq!((two.mode, two.from_origin), (Mode::Checkout, false));
        assert_eq!(two.model, Some(selection()));
        // A project made by name stays in its folder until it has a thread.
        let new = defaults(&config, "one", "/home/u/new/idea", false);
        assert_eq!(new.mode, Mode::Checkout);
        assert_eq!(
            defaults(&config, "one", "/home/u/new/idea", true).mode,
            Mode::Worktree
        );
        assert_eq!(
            defaults(&config, "one", "/home/u/newer", false).mode,
            Mode::Worktree
        );
        // A server that says nothing: the built-in values.
        assert_eq!(defaults(&json!({}), "one", "/", false), Defaults::default());
    }

    #[test]
    fn the_base_of_a_worktree_is_the_default_branch_else_the_checked_out_one() {
        let answer = json!({"isRepo": true, "refs": [
            {"name": "topic", "current": true, "isDefault": false},
            {"name": "main", "current": false, "isDefault": true},
            {"name": "origin/main", "isRemote": true},
        ]});
        let refs = Refs::read(&answer);
        let base = refs.default_base().expect("a base");
        assert_eq!(base.name, "main");
        assert_eq!(
            branch_words(Mode::Worktree, Some(base), true),
            "From main (remote)"
        );
        assert_eq!(branch_words(Mode::Worktree, Some(base), false), "From main");
        let remote = refs.named("origin/main");
        assert_eq!(
            branch_words(Mode::Worktree, remote, true),
            "From origin/main"
        );
        assert_eq!(branch_words(Mode::Checkout, refs.current(), true), "topic");
        assert_eq!(branch_words(Mode::Worktree, None, true), "Select ref");
        assert!(!Refs::read(&json!({"isRepo": false, "refs": []})).is_repo);
    }

    #[test]
    fn the_contract_reads_a_launch() {
        use talia_contracts_rpc::OrchestrationV2ThreadLaunchInput as Input;

        let mut launch = Launch {
            thread: "thread:1".into(),
            message: "message:1".into(),
            project: "p".into(),
            text: "Fix the lamp".into(),
            model: selection(),
            access: "full-access".into(),
            workspace: Workspace::Worktree {
                base: "main".into(),
                from_origin: true,
            },
            pictures: Vec::new(),
            files: Vec::new(),
            context: None,
            group: None,
            reuse: false,
        };
        let payload = launch.payload("command:1", "Fix the lamp", json!([]));
        assert_eq!(
            payload["workspaceStrategy"],
            json!({"type": "worktree", "baseRef": "main", "startFromOrigin": true})
        );
        serde_json::from_value::<Input>(payload).unwrap();
        for workspace in [
            Workspace::Checkout { branch: None },
            Workspace::Checkout {
                branch: Some("topic".into()),
            },
            Workspace::Existing {
                path: "/w".into(),
                branch: Some("topic".into()),
            },
        ] {
            launch.workspace = workspace;
            serde_json::from_value::<Input>(launch.payload("command:2", "t", json!([]))).unwrap();
        }
    }
}
