//! A running thread that moves itself into a new worktree
//! (`WorktreeMcpService.ts`, behind the agents' `t3_worktree_handoff`). The
//! project's folder is only read, so what is not committed there stays there.
//! A worktree and its branch are removed again when the thread cannot be moved
//! into it.

use std::path::Path;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts_rpc::VcsListRefsInput;
use talia_git::{GitDriver, LocalStatusOptions, NewWorktree, RemoveWorktree, WorktreeSettings};
use talia_kernel::{WorktreeHandoff, WorktreeToolError};
use talia_model::{ProjectId, ThreadId};

use crate::launches::SEVERAL_REPOSITORIES;

/// The calling thread as it is stored.
#[derive(Clone, Debug)]
pub struct HandoffThread {
    pub project_id: ProjectId,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub archived: bool,
}

#[derive(Clone, Debug)]
pub struct HandoffProject {
    pub workspace_root: String,
    /// It tracks a repository beside its own.
    pub several_repositories: bool,
}

/// How the setup script of the new worktree went.
#[derive(Clone, Debug)]
pub enum Setup {
    Started { script: String, terminal: String },
    NoScript,
    Failed(String),
}

/// What the handoff needs from the server besides git.
#[async_trait]
pub trait HandoffHost: Send + Sync {
    /// `None` when there is no such thread, or it is deleted.
    async fn thread(&self, thread_id: &ThreadId) -> Result<Option<HandoffThread>, String>;
    async fn project(&self, project_id: &ProjectId) -> Result<Option<HandoffProject>, String>;
    /// The setting `newWorktreesStartFromOrigin` for the project.
    async fn start_from_origin(&self, project_id: &ProjectId) -> bool;
    async fn worktree_settings(&self, project_folder: &str) -> WorktreeSettings;
    /// Whether the repository's own code may run for this thread now.
    async fn may_run_project_commands(&self, thread_id: &ThreadId) -> bool;
    /// Commits `command`, the update that moves the thread. `Ok` says how the
    /// message `message_id` was scheduled, if it was; `Err` is what the agent
    /// reads.
    async fn bind(&self, command: Value, message_id: &str) -> Result<Option<&'static str>, String>;
    async fn set_up(&self, thread_id: &ThreadId, project_id: &ProjectId, worktree: &str) -> Setup;
    /// Reads the new folder's status, without waiting.
    fn refresh(&self, worktree: &str);
}

fn refused(code: &'static str, message: impl Into<String>) -> WorktreeToolError {
    WorktreeToolError {
        code,
        message: message.into(),
    }
}

fn invalid(message: impl Into<String>) -> WorktreeToolError {
    refused("invalid_request", message)
}

/// `asOperationFailed`.
fn failed<E: std::fmt::Display>(what: &str) -> impl FnOnce(E) -> WorktreeToolError + '_ {
    move |error| refused("operation_failed", format!("{what}: {error}"))
}

fn already(thread_id: &ThreadId, worktree: &str) -> WorktreeToolError {
    refused(
        "already_in_worktree",
        format!("Thread '{thread_id}' is already attached to worktree '{worktree}'."),
    )
}

pub(crate) async fn load_thread(
    host: &dyn HandoffHost,
    thread_id: &ThreadId,
) -> Result<HandoffThread, WorktreeToolError> {
    let what = format!("Unable to read thread {thread_id}");
    let found = host.thread(thread_id).await.map_err(failed(&what))?;
    found.ok_or_else(|| {
        refused(
            "thread_not_found",
            format!("Thread '{thread_id}' was not found."),
        )
    })
}

pub(crate) async fn load_project(
    host: &dyn HandoffHost,
    thread_id: &ThreadId,
    project_id: &ProjectId,
) -> Result<HandoffProject, WorktreeToolError> {
    let what = format!("Unable to read project {project_id}");
    let found = host.project(project_id).await.map_err(failed(&what))?;
    found.ok_or_else(|| {
        refused(
            "project_not_found",
            format!("Project '{project_id}' was not found for thread '{thread_id}'."),
        )
    })
}

/// Git as it may run for the thread now: without the repository's hooks below
/// Full access.
async fn git_for(host: &dyn HandoffHost, git: &GitDriver, thread_id: &ThreadId) -> GitDriver {
    if host.may_run_project_commands(thread_id).await {
        git.clone()
    } else {
        git.without_hooks()
    }
}

struct Base {
    /// As asked for, or the branch of the project's folder.
    name: String,
    start: String,
    merge_base: String,
    from_origin: bool,
}

/// Everything that is refused before anything is made.
async fn base_of(
    host: &dyn HandoffHost,
    git: &GitDriver,
    request: &WorktreeHandoff,
    thread: &HandoffThread,
    project: &HandoffProject,
) -> Result<Base, WorktreeToolError> {
    let cwd = project.workspace_root.as_str();
    let root = Path::new(cwd);
    let unreadable = "Unable to read git status";
    let repository = git.detect_repository(root).await;
    if repository.map_err(failed(unreadable))?.is_none() {
        return Err(invalid(format!(
            "Project workspace '{cwd}' is not a git repository."
        )));
    }
    let options = LocalStatusOptions {
        include_divergence: false,
        include_branch_changes: false,
        ..LocalStatusOptions::default()
    };
    let status = git.status_details_local(root, options).await;
    let status = status.map_err(failed(unreadable))?;
    let branches = git.list_local_branch_names(root).await;
    let branches = branches.map_err(failed("Unable to list branches"))?;
    let branch = request.branch.as_str();
    if branches.iter().any(|name| name == branch) {
        let checkout = checkout_of(git, cwd, branch).await;
        let at = checkout
            .as_ref()
            .map(|path| format!(" and is checked out at '{path}'"));
        let too = if checkout.is_some() {
            " and its worktree"
        } else {
            ""
        };
        return Err(invalid(format!(
            "Branch '{branch}' already exists{}. Choose a different branch name, or delete the existing branch{too} first.",
            at.unwrap_or_default()
        )));
    }
    let name = match &request.base_ref {
        Some(name) => name.clone(),
        None => status.branch.ok_or_else(|| {
            invalid("Could not determine the current branch of the project workspace (detached HEAD?). Pass baseRef explicitly.")
        })?,
    };
    let mut base = Base {
        start: name.clone(),
        merge_base: name.clone(),
        from_origin: false,
        name,
    };
    let wants_origin = match request.start_from_origin {
        Some(wanted) => wanted,
        None => host.start_from_origin(&thread.project_id).await,
    };
    if wants_origin {
        let git = git_for(host, git, &request.thread_id).await;
        let what = format!("Unable to fetch the remote base of '{}'", base.name);
        let fetched = git.fetch_worktree_base_commit(root, &base.name, None).await;
        if let Some(fetched) = fetched.map_err(failed(&what))? {
            base.start = fetched.commit_sha;
            base.merge_base = format!("refs/remotes/{}", fetched.remote_ref_name);
            base.from_origin = true;
        }
    }
    Ok(base)
}

async fn checkout_of(git: &GitDriver, cwd: &str, branch: &str) -> Option<String> {
    let input = json!({ "cwd": cwd, "query": branch, "refKind": "local" });
    let input: VcsListRefsInput = serde_json::from_value(input).ok()?;
    let found = git.list_refs(&input).await.ok()?;
    let found = serde_json::to_value(found.refs).ok()?;
    let found = found.as_array()?.iter();
    let mut named =
        found.filter(|entry| entry["name"] == branch && entry["isRemote"] != Value::Bool(true));
    let path = named.next()?["worktreePath"].as_str()?;
    Some(path.to_owned())
}

/// `performHandoff`. The caller lets one run at a time per thread, and keeps it
/// running when the agent goes away.
pub async fn handoff(
    host: &dyn HandoffHost,
    git: &GitDriver,
    request: &WorktreeHandoff,
) -> Result<Value, WorktreeToolError> {
    let thread_id = &request.thread_id;
    let thread = load_thread(host, thread_id).await?;
    if let Some(worktree) = &thread.worktree_path {
        return Err(already(thread_id, worktree));
    }
    if thread.archived {
        return Err(invalid(format!(
            "Thread '{thread_id}' is archived and cannot be handed off to a worktree."
        )));
    }
    let project = load_project(host, thread_id, &thread.project_id).await?;
    if project.several_repositories {
        return Err(invalid(SEVERAL_REPOSITORIES));
    }
    let base = base_of(host, git, request, &thread, &project).await?;

    let root = Path::new(&project.workspace_root);
    let settings = host.worktree_settings(&project.workspace_root).await;
    let wanted = NewWorktree {
        cwd: root.into(),
        ref_name: base.start.clone(),
        new_ref_name: Some(request.branch.clone()),
        base_ref_name: Some(base.merge_base.clone()),
        path: None,
    };
    let creating = git_for(host, git, thread_id).await;
    let made = creating.create_worktree(&wanted, &settings, None).await;
    let made = made.map_err(failed("Unable to create the worktree"))?;

    let delivery = match bind(host, request, &made.ref_name, &made.path).await {
        Ok(delivery) => delivery,
        Err(error) => {
            let git = git_for(host, git, thread_id).await;
            remove(&git, root, &made.path, &made.ref_name).await;
            return Err(error);
        }
    };
    host.refresh(&made.path);

    let mut below_full_access = false;
    let mut setup = json!({ "status": "skipped" });
    if request.run_setup_script {
        if host.may_run_project_commands(thread_id).await {
            setup = match host.set_up(thread_id, &thread.project_id, &made.path).await {
                Setup::Started { script, terminal } => {
                    json!({ "status": "started", "scriptName": script, "terminalId": terminal })
                }
                Setup::NoScript => json!({ "status": "no-script" }),
                Setup::Failed(detail) => json!({ "status": "failed", "detail": detail }),
            };
        } else {
            below_full_access = true;
        }
    }
    let (continuation, mut note) = match delivery {
        Some(delivery) => (
            json!({ "status": "scheduled", "delivery": delivery }),
            "Handoff recorded. Changing the workspace ends this provider turn. The follow-up runs in the worktree and picks up the conversation. The worktree stays after the thread is deleted.".to_owned(),
        ),
        None => (
            json!({ "status": "skipped" }),
            "Handoff recorded. The next message runs in the worktree. The worktree stays after the thread is deleted.".to_owned(),
        ),
    };
    if below_full_access {
        note.push_str(
            " Project setup scripts do not run for a handoff from a thread below Full access.",
        );
    }
    Ok(json!({
        "worktreePath": made.path,
        "branch": made.ref_name,
        "baseRef": base.name,
        "startedFromOrigin": base.from_origin,
        "setupScript": setup,
        "continuation": continuation,
        "note": note,
    }))
}

/// Moves the thread, unless it was moved or archived while git worked.
async fn bind(
    host: &dyn HandoffHost,
    request: &WorktreeHandoff,
    branch: &str,
    worktree: &str,
) -> Result<Option<&'static str>, WorktreeToolError> {
    let thread_id = &request.thread_id;
    let thread = load_thread(host, thread_id).await?;
    if let Some(other) = &thread.worktree_path {
        return Err(already(thread_id, other));
    }
    if thread.archived {
        return Err(invalid(format!(
            "Thread '{thread_id}' was archived while the worktree was being created; the handoff was rolled back."
        )));
    }
    let mut command = json!({
        "type": "thread.metadata.update",
        "commandId": request.command_id,
        "threadId": thread_id,
        "branch": branch,
        "worktreePath": worktree,
        "expectedWorktreePath": null,
    });
    let message = &request.message_id;
    let continuation = match (&request.continuation_prompt, &request.resume_run_id) {
        (Some(text), _) => Some(json!({ "messageId": message, "text": text })),
        (None, Some(run)) => Some(json!({ "messageId": message, "resumeRunId": run })),
        (None, None) => None,
    };
    if let (Value::Object(fields), Some(continuation)) = (&mut command, continuation) {
        fields.insert("continuation".into(), continuation);
    }
    host.bind(command, message).await.map_err(|reason| {
        refused(
            "operation_failed",
            format!("Unable to re-point the thread at the worktree: {reason}"),
        )
    })
}

/// Takes back a worktree that no thread was moved into, and its branch.
async fn remove(git: &GitDriver, root: &Path, worktree: &str, branch: &str) {
    let request = RemoveWorktree {
        cwd: root.into(),
        path: worktree.into(),
        force: true,
        allow_untracked: false,
    };
    if let Err(error) = git.remove_worktree(&request).await {
        tracing::warn!(%error, worktree, "could not remove the worktree of a failed handoff");
        return;
    }
    if let Err(error) = git.delete_local_branch(root, branch, true).await {
        tracing::warn!(%error, branch, "could not delete the branch of a failed handoff");
    }
}
