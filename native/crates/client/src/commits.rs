//! Commit, push, pull requests and opening things in an editor: the requests, and what their answers mean.
//!
//! The rules of what is offered, and the words, are those of the redesigned web app
//! (`GitActionsControl.logic.ts`); `tests/upstream/commits.mjs` records its answers.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::rpc::Refusal;

pub mod editors;
mod offers;
mod progress;
pub mod pulls;

pub use offers::{
    Confirmation, Item, Items, confirmation, feature_branch_unavailable, needs_confirmation,
};
pub use progress::{Done, Next, Progress, elapsed, failure_words};

/// What `subscribeVcsStatus` says of a checkout, the two halves of it put together
/// (`mergeGitStatusParts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub is_repo: bool,
    /// The branch that is checked out, none for a detached head.
    pub ref_name: Option<String>,
    pub is_default_ref: bool,
    pub has_primary_remote: bool,
    pub has_changes: bool,
    pub files: Vec<ChangedFile>,
    /// How many files are changed, and their lines, where the server sums them.
    pub changed_files: u64,
    pub insertions: u64,
    pub deletions: u64,
    /// The number of the branch's change request, open or not.
    pub request_number: Option<u64>,
    /// The folder the files' paths start at.
    pub root: Option<String>,
    /// `kind` of the source control provider.
    pub provider: Option<String>,
    pub has_upstream: bool,
    pub ahead: u64,
    pub behind: u64,
    pub ahead_of_default: Option<u64>,
    /// A pull request of this branch is open.
    pub open_request: bool,
    /// The branch's change request, where its address says which repository it is in.
    pub request: Option<pulls::PullRef>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub insertions: u64,
    pub deletions: u64,
    /// `added`, `modified`, `deleted`, `renamed` or `untracked`.
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Local {
    is_repo: bool,
    #[serde(default)]
    ref_name: Option<String>,
    #[serde(default)]
    is_default_ref: bool,
    #[serde(default)]
    has_primary_remote: bool,
    #[serde(default)]
    has_working_tree_changes: bool,
    #[serde(default)]
    working_tree: Tree,
    #[serde(default)]
    source_control_provider: Option<Provider>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tree {
    #[serde(default)]
    files: Vec<ChangedFile>,
    #[serde(default)]
    file_count: Option<u64>,
    #[serde(default)]
    insertions: u64,
    #[serde(default)]
    deletions: u64,
    #[serde(default)]
    root_path: Option<String>,
}

#[derive(Deserialize)]
struct Provider {
    kind: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Remote {
    #[serde(default)]
    has_upstream: bool,
    #[serde(default)]
    ahead_count: u64,
    #[serde(default)]
    behind_count: u64,
    #[serde(default)]
    ahead_of_default_count: Option<u64>,
    #[serde(default)]
    pr: Option<Request>,
}

#[derive(Deserialize)]
struct Request {
    state: String,
    #[serde(default)]
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
}

impl Status {
    fn set_local(&mut self, local: Local) {
        self.is_repo = local.is_repo;
        self.ref_name = local.ref_name;
        self.is_default_ref = local.is_default_ref;
        self.has_primary_remote = local.has_primary_remote;
        self.has_changes = local.has_working_tree_changes;
        let tree = &local.working_tree;
        let listed = u64::try_from(tree.files.len()).unwrap_or(u64::MAX);
        self.changed_files = tree.file_count.unwrap_or(listed);
        self.insertions = tree.insertions;
        self.deletions = tree.deletions;
        self.files = local.working_tree.files;
        self.root = local.working_tree.root_path;
        self.provider = local.source_control_provider.map(|provider| provider.kind);
    }

    fn set_remote(&mut self, remote: Remote) {
        self.has_upstream = remote.has_upstream;
        self.ahead = remote.ahead_count;
        self.behind = remote.behind_count;
        self.ahead_of_default = remote.ahead_of_default_count;
        self.open_request = remote.pr.as_ref().is_some_and(|pr| pr.state == "open");
        self.request_number = remote.pr.as_ref().map(|pr| pr.number);
        self.request = remote
            .pr
            .and_then(|pr| pulls::of_branch(pr.number, &pr.url, pr.title, pr.state));
    }

    /// Takes in one event of the stream. An event that cannot be read changes nothing.
    pub fn apply(current: &mut Option<Self>, event: &Value) {
        let local = || Local::deserialize(&event["local"]).ok();
        let remote = || match &event["remote"] {
            // No word of the remote yet: nothing is known to be ahead or behind.
            Value::Null => Some(Remote {
                ahead_of_default_count: Some(0),
                ..Remote::default()
            }),
            remote => Remote::deserialize(remote).ok(),
        };
        match event["_tag"].as_str() {
            Some("snapshot") => {
                let (Some(local), Some(remote)) = (local(), remote()) else {
                    return;
                };
                let mut status = Self::default();
                status.set_local(local);
                status.set_remote(remote);
                *current = Some(status);
            }
            Some("localUpdated") => {
                let Some(local) = local() else { return };
                current.get_or_insert_default().set_local(local);
            }
            Some("remoteUpdated") => {
                let Some(remote) = remote() else { return };
                let status = current.get_or_insert_with(|| Self {
                    is_repo: true,
                    ..Self::default()
                });
                status.set_remote(remote);
            }
            _ => {}
        }
    }

    /// What the provider calls a request to merge.
    #[must_use]
    pub fn term(&self) -> Term {
        match self.provider.as_deref() {
            None
            | Some(
                "github" | "cursor-origin" | "gitcafe" | "tanstack-source" | "forgejo"
                | "bitbucket" | "azure-devops",
            ) => Term::Pull,
            Some("gitlab") => Term::Merge,
            Some(_) => Term::Change,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Term {
    #[default]
    Pull,
    Merge,
    Change,
}

impl Term {
    #[must_use]
    pub fn short(self) -> &'static str {
        match self {
            Self::Pull => "PR",
            Self::Merge => "MR",
            Self::Change => "change request",
        }
    }

    #[must_use]
    pub fn long(self) -> &'static str {
        match self {
            Self::Pull => "pull request",
            Self::Merge => "merge request",
            Self::Change => "change request",
        }
    }
}

/// What `git.runStackedAction` can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stacked {
    Commit,
    Push,
    CreatePr,
    CommitPush,
    CommitPushPr,
}

impl Stacked {
    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Push => "push",
            Self::CreatePr => "create_pr",
            Self::CommitPush => "commit_push",
            Self::CommitPushPr => "commit_push_pr",
        }
    }

    /// The one the server names so.
    #[must_use]
    pub fn read(wire: &str) -> Option<Self> {
        [
            Self::Commit,
            Self::Push,
            Self::CreatePr,
            Self::CommitPush,
            Self::CommitPushPr,
        ]
        .into_iter()
        .find(|one| one.wire() == wire)
    }

    /// What the notice of a failure calls it (`gitStackedActionTitle`).
    #[must_use]
    pub fn title(self, term: Term) -> String {
        match self {
            Self::Commit => "Commit".to_owned(),
            Self::Push => "Push".to_owned(),
            Self::CreatePr => format!("Create {}", term.short()),
            Self::CommitPush => "Commit & push".to_owned(),
            Self::CommitPushPr => format!("Commit, push & {}", term.short()),
        }
    }

    #[must_use]
    pub fn commits(self) -> bool {
        matches!(self, Self::Commit | Self::CommitPush | Self::CommitPushPr)
    }
}

/// One run of `git.runStackedAction`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub action_id: String,
    pub cwd: String,
    pub action: Stacked,
    /// None has the server write one.
    pub message: Option<String>,
    /// None commits every changed file.
    pub files: Option<Vec<String>>,
    /// Commit on a new branch that the server names.
    pub feature_branch: bool,
    /// The branch the user saw; the action fails if the checkout has moved off it.
    pub expected_branch: Option<String>,
    pub thread: Option<String>,
    pub project: Option<String>,
}

impl Run {
    pub const METHOD: &str = "git.runStackedAction";

    #[must_use]
    pub fn payload(&self) -> Value {
        let mut payload = Map::new();
        payload.insert("actionId".into(), json!(self.action_id));
        payload.insert("cwd".into(), json!(self.cwd));
        payload.insert("action".into(), json!(self.action.wire()));
        let message = self.message.as_deref().map(str::trim);
        if let Some(message) = message.filter(|message| !message.is_empty()) {
            payload.insert("commitMessage".into(), json!(message));
        }
        if self.feature_branch {
            payload.insert("featureBranch".into(), json!(true));
        }
        if let Some(branch) = &self.expected_branch {
            payload.insert("expectedBranch".into(), json!(branch));
        }
        if let Some(files) = self.files.as_ref().filter(|files| !files.is_empty()) {
            payload.insert("filePaths".into(), json!(files));
        }
        if let Some(thread) = &self.thread {
            payload.insert("threadId".into(), json!(thread));
        }
        if let Some(project) = &self.project {
            payload.insert("projectId".into(), json!(project));
        }
        Value::Object(payload)
    }
}

/// What a request answered instead of doing it, as the web app puts it
/// (`toBranchActionErrorMessage`): git's own detail where there is one.
#[must_use]
pub fn refusal_words(refusal: &Refusal) -> String {
    // An error without a `message` arrives as the JSON of its fields.
    let Ok(error) = serde_json::from_str::<Value>(&refusal.text) else {
        return refusal.text.clone();
    };
    let field = |name: &str| error[name].as_str().unwrap_or_default();
    let detail = field("detail");
    match refusal.tag.as_str() {
        "GitCommandError" => match error["reason"].as_str() {
            Some(reason) => format!("{detail} ({reason})"),
            None => detail.to_owned(),
        },
        "GitManagerError" => format!("Git manager failed in {}: {detail}", field("operation")),
        "TextGenerationError" => {
            format!("Text generation failed in {}: {detail}", field("operation"))
        }
        "PullRequestUnavailableError" => unavailable_words(&error),
        _ if !detail.is_empty() => detail.to_owned(),
        _ => without_detail(refusal, &error).unwrap_or_else(|| refusal.text.clone()),
    }
}

/// The words of a `PullRequestUnavailableError`, which the wire has no words of.
fn unavailable_words(error: &Value) -> String {
    let field = |name: &str| error[name].as_str().filter(|word| !word.is_empty());
    let requirement = field("requirement");
    match field("reason").unwrap_or_default() {
        "cli-missing" => requirement
            .unwrap_or("The tool this host is read through is not installed or set up.")
            .to_owned(),
        "cli-unauthenticated" => requirement
            .unwrap_or("This host has no working credentials.")
            .to_owned(),
        "provider-unsupported" => {
            "Change requests cannot be browsed for this project's host yet.".to_owned()
        }
        "repository-without-project" => match field("host") {
            Some(host) => format!(
                "No project here is on {host}. Add any {host} project to read its change requests."
            ),
            None => format!(
                "{} is not a project here. Add it as a project to read its change requests.",
                field("repository").unwrap_or("This repository")
            ),
        },
        // A reason of a newer server.
        _ => requirement
            .unwrap_or("This pull request cannot be read now.")
            .to_owned(),
    }
}

/// The errors of git and its like that have no words of their own (`vcs.ts`, `git.ts`).
fn without_detail(refusal: &Refusal, error: &Value) -> Option<String> {
    let field = |name: &str| error[name].as_str().unwrap_or_default();
    let count = |name: &str| error[name].as_u64().unwrap_or_default();
    let process = || {
        format!(
            "{}: {} ({})",
            field("operation"),
            field("command"),
            field("cwd")
        )
    };
    let words = match refusal.tag.as_str() {
        "GitPullRequestMaterializationError" => format!(
            "Failed to materialize pull request #{} branch {} as {}.",
            count("pullRequestNumber"),
            field("headBranch"),
            field("localBranch")
        ),
        "IssueUnavailableError" => crate::issues::said(refusal),
        "VcsCheckpointStorageError" => {
            format!("Could not {} checkpoint objects.", field("stage"))
        }
        "VcsProcessSpawnError" => format!("VCS process failed to spawn in {}", process()),
        "VcsProcessTimeoutError" => format!(
            "VCS process timed out in {} after {}ms",
            process(),
            count("timeoutMs")
        ),
        "VcsProcessStdinWriteError" => format!(
            "VCS process failed to write {} bytes to stdin in {}",
            count("stdinBytes"),
            process()
        ),
        "VcsProcessOutputReadError" => format!(
            "VCS process failed to read {} in {}",
            field("stream"),
            process()
        ),
        "VcsProcessOutputLimitError" => format!(
            "VCS process {} produced {} bytes in {}, exceeding the {} byte limit",
            field("stream"),
            count("observedBytes"),
            process(),
            count("maxBytes")
        ),
        "VcsProcessMissingExitCodeError" => {
            format!(
                "VCS process completed without an exit code in {}",
                process()
            )
        }
        _ => return None,
    };
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(changes: bool) -> Value {
        json!({
            "isRepo": true, "refName": "main", "isDefaultRef": true, "hasPrimaryRemote": false,
            "hasWorkingTreeChanges": changes,
            "workingTree": {"rootPath": "/work", "insertions": 1, "deletions": 0,
                "files": [{"path": "a.rs", "insertions": 1, "deletions": 0}]},
        })
    }

    #[test]
    fn a_status_is_put_together_from_its_events() {
        let mut status = None;
        Status::apply(
            &mut status,
            &json!({"_tag": "snapshot", "local": local(true), "remote": null}),
        );
        let read = status.clone().unwrap();
        assert!(read.has_changes && !read.has_upstream);
        assert_eq!(read.ahead_of_default, Some(0));
        assert_eq!(read.files[0].path, "a.rs");

        Status::apply(
            &mut status,
            &json!({"_tag": "remoteUpdated", "remote": {"hasUpstream": true, "aheadCount": 2,
                "behindCount": 0, "pr": {"state": "open"}}}),
        );
        Status::apply(
            &mut status,
            &json!({"_tag": "localUpdated", "local": local(false)}),
        );
        let read = status.clone().unwrap();
        assert!(!read.has_changes && read.has_upstream && read.open_request);
        assert_eq!((read.ahead, read.ahead_of_default), (2, None));

        Status::apply(&mut status, &json!({"_tag": "localUpdated", "local": 7}));
        assert_eq!(status, Some(read));
    }

    #[test]
    fn a_run_says_only_what_was_chosen() {
        let mut run = Run {
            action_id: "action-1".into(),
            cwd: "/work".into(),
            action: Stacked::Commit,
            message: Some("  ".into()),
            files: Some(Vec::new()),
            feature_branch: false,
            expected_branch: None,
            thread: None,
            project: None,
        };
        assert_eq!(
            run.payload(),
            json!({"actionId": "action-1", "cwd": "/work", "action": "commit"})
        );
        run.message = Some(" Light the lamp\n".into());
        run.files = Some(vec!["a.rs".into()]);
        run.feature_branch = true;
        run.expected_branch = Some("main".into());
        run.thread = Some("t1".into());
        assert_eq!(
            run.payload(),
            json!({"actionId": "action-1", "cwd": "/work", "action": "commit",
                "commitMessage": "Light the lamp", "featureBranch": true,
                "expectedBranch": "main", "filePaths": ["a.rs"], "threadId": "t1"})
        );
    }

    #[test]
    fn a_refusal_of_git_says_its_detail() {
        let refusal = |tag: &str, text: &str| Refusal {
            tag: tag.into(),
            text: text.into(),
        };
        let git = refusal(
            "GitCommandError",
            r#"{"_tag":"GitCommandError","detail":"The push was rejected.","reason":"push_rejected_by_remote"}"#,
        );
        assert_eq!(
            refusal_words(&git),
            "The push was rejected. (push_rejected_by_remote)"
        );
        let manager = refusal(
            "GitManagerError",
            r#"{"operation":"runStackedAction","detail":"No branch."}"#,
        );
        assert_eq!(
            refusal_words(&manager),
            "Git manager failed in runStackedAction: No branch."
        );
        assert_eq!(
            refusal_words(&refusal("E", "Not connected.")),
            "Not connected."
        );
    }
}
