//! The folder of a thread that works in several repositories
//! (`workspace/TaskFolders.ts`): the project folder and each chosen repository
//! at the same places relative to each other, every one on the thread's branch.
//! What deletes is all in `remove.rs`.

mod add;
pub(crate) mod approvals;
mod create;
mod folders;
mod layout;
mod names;
mod plan;
mod remove;
mod rename;
mod repositories;
pub(crate) mod rpc;
pub(crate) mod store;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use talia_app::RpcError;

pub(crate) use create::{
    Created, Creation, MadeBranch, left_out_detail, link_folder, noting_branch, still_at,
};
pub(crate) use layout::{Asker, Commands, is_unfinished};
pub(crate) use plan::{Chosen, Plan, require_some_repository};
pub(crate) use remove::{
    ELSEWHERE, ONLY_HERE, Removal, Teardown, Who, checkouts, holds_only, is_gone, is_only_links,
    lies_in, remove_links, unregister_gone,
};
pub use repositories::{
    Unscanned, discover_folders, every_project_folder, merge_project_folders, project_folders,
};

/// Upstream's `TaskFolder`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Folder {
    pub root: String,
    pub project_id: String,
    pub project_root: String,
    /// The folder `root` stands in for: a path below it sits at the same
    /// place below `root`.
    pub anchor: String,
    /// Where the project folder sits inside `root`: the thread's worktree.
    pub project_path: String,
    /// False when the project folder is no repository: `project_path` then
    /// links to its files.
    pub project_is_worktree: bool,
    pub repositories: Vec<Repository>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Repository {
    pub repository_path: String,
    pub worktree_path: String,
    pub name: String,
}

impl Folder {
    /// Where `source`, a folder below the anchor, is in this task folder.
    fn mapped(&self, source: &str) -> String {
        let relative = Path::new(source)
            .strip_prefix(&self.anchor)
            .unwrap_or(Path::new(""));
        joined(&self.root, relative)
    }
}

fn joined(folder: &str, relative: &Path) -> String {
    if relative.as_os_str().is_empty() {
        folder.to_owned()
    } else {
        Path::new(folder)
            .join(relative)
            .to_string_lossy()
            .into_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Plan,
    Create,
    AddRepository,
    Remove,
    Read,
    Approve,
}

impl Operation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Create => "create",
            Self::AddRepository => "add-repository",
            Self::Remove => "remove",
            Self::Read => "read",
            Self::Approve => "approve",
        }
    }
}

/// Upstream's `TaskFolderError`. `detail` is what the user reads.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{detail}")]
pub(crate) struct TaskError {
    pub operation: Operation,
    pub detail: String,
    pub cause: Option<Value>,
}

impl TaskError {
    pub fn new(operation: Operation, detail: impl Into<String>) -> Self {
        Self {
            operation,
            detail: detail.into(),
            cause: None,
        }
    }

    pub fn wire(&self) -> Value {
        let mut error = json!({
            "_tag": "TaskFolderError",
            "operation": self.operation.as_str(),
            "detail": self.detail,
        });
        if let (Some(cause), Some(error)) = (&self.cause, error.as_object_mut()) {
            error.insert("cause".to_owned(), cause.clone());
        }
        error
    }
}

impl From<TaskError> for RpcError {
    fn from(error: TaskError) -> Self {
        RpcError::Fail(error.wire())
    }
}

/// What upstream's messages quote of a failed Git command (`failureDetail`):
/// its detail alone, without where it ran.
fn detail_of(error: &talia_git::Error) -> String {
    match error {
        talia_git::Error::Git(error) => error.detail.clone(),
        talia_git::Error::Exit(error) => error.detail.clone(),
        other => other.to_string(),
    }
}

/// Upstream's `fail(operation, prefix)`.
fn failed<E: std::fmt::Display>(
    operation: Operation,
    prefix: &'static str,
) -> impl Fn(E) -> TaskError {
    move |cause| TaskError {
        operation,
        detail: format!("{prefix}: {cause}"),
        cause: Some(crate::error::defect("Error", &cause)),
    }
}

/// The deepest folders first.
fn by_depth(path: &str) -> std::cmp::Reverse<usize> {
    std::cmp::Reverse(Path::new(path).components().count())
}

fn absolute(path: &str) -> PathBuf {
    talia_git::resolve_path(Path::new(path), "")
}
