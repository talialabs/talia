//! A running thread that moves itself into a new worktree
//! (`WorktreeMcpService.ts`, behind the agents' `t3_worktree_handoff`). The
//! project's folder is only read, so what is not committed there stays there.
//! A project with repositories of its own gives a task folder with a worktree
//! of each. A worktree and its branch are removed again when the thread cannot
//! be moved into it.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts_rpc::VcsListRefsInput;
use talia_git::{
    GitDriver, LocalStatusOptions, NewWorktree, RemoveWorktree, WorktreeEvent, WorktreeProgress,
    WorktreeSettings,
};
use talia_kernel::{WorktreeHandoff, WorktreeToolError};
use talia_model::{ProjectId, RunId, ThreadId};
use tokio_util::sync::CancellationToken;

use crate::feature::Services;
use crate::tasks::{
    Asker, Created, Creation, Plan, left_out_detail, noting_branch, require_some_repository,
    still_at,
};
use crate::worktree_base;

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
    /// The threads, this one among them, that work in `path` or below it.
    async fn threads_in(&self, path: &str) -> Result<Vec<String>, String>;
    /// Whether a stop of the run was asked for (`hasRunInterruptRequest`).
    async fn stop_reached(&self, thread_id: &ThreadId, run: &RunId) -> Result<bool, String>;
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

/// What the handoff made of one checkout, as far as it got.
type Claimed = Arc<Mutex<Option<String>>>;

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
    /// Each repository of a task folder starts from its remote too.
    wants_origin: bool,
}

/// Everything that is refused before anything is made.
async fn base_of(
    host: &dyn HandoffHost,
    git: &GitDriver,
    request: &WorktreeHandoff,
    thread: &HandoffThread,
    project: &HandoffProject,
    project_is_repository: bool,
) -> Result<Base, WorktreeToolError> {
    let cwd = project.workspace_root.as_str();
    let root = Path::new(cwd);
    // A plain folder of repositories has no branch of its own.
    let mut current = None;
    let mut branches = Vec::new();
    if project_is_repository {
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
        current = status.map_err(failed(unreadable))?.branch;
        let listed = git.list_local_branch_names(root).await;
        branches = listed.map_err(failed("Unable to list branches"))?;
    }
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
        // Each repository starts from its own default branch.
        None if !project_is_repository => "HEAD".to_owned(),
        None => current.ok_or_else(|| {
            invalid("Could not determine the current branch of the project workspace (detached HEAD?). Pass baseRef explicitly.")
        })?,
    };
    let mut base = Base {
        start: name.clone(),
        merge_base: name.clone(),
        from_origin: false,
        wants_origin: false,
        name,
    };
    base.wants_origin = match request.start_from_origin {
        Some(wanted) => wanted,
        None => host.start_from_origin(&thread.project_id).await,
    };
    if base.wants_origin && project_is_repository {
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

/// What a handoff made for the thread.
struct Made {
    path: String,
    branch: String,
    from_origin: bool,
    /// Said of the repositories that were left out.
    left_out: Option<String>,
    /// The task folder, to take back with it.
    folder: Option<Created>,
    /// Where git started the branch of a single worktree, when this move made it.
    started_at: Option<String>,
}

/// The task folder that a worktree of the project is, with every repository:
/// the agent cannot pick them. `None` for a single checkout.
async fn folder_plan(
    folders: &Services,
    project_id: &ProjectId,
) -> Result<Option<Plan>, WorktreeToolError> {
    let what = "Unable to read the project's repositories";
    let plan = folders.plan_every_repository(project_id.as_str()).await;
    let plan = plan.map_err(failed(what))?;
    require_some_repository(plan.as_ref()).map_err(invalid)?;
    Ok(plan)
}

async fn single(
    host: &dyn HandoffHost,
    git: &GitDriver,
    request: &WorktreeHandoff,
    project: &HandoffProject,
    base: &Base,
    cancel: &CancellationToken,
) -> Result<Made, WorktreeToolError> {
    let settings = host.worktree_settings(&project.workspace_root).await;
    let wanted = NewWorktree {
        cwd: project.workspace_root.as_str().into(),
        ref_name: base.start.clone(),
        new_ref_name: Some(request.branch.clone()),
        base_ref_name: Some(base.merge_base.clone()),
        path: None,
    };
    let creating = git.with_cancel(cancel.clone());
    let creating = git_for(host, &creating, &request.thread_id).await;
    let at = creating.resolve_commit(&wanted.cwd, &wanted.ref_name).await;
    let claimed = Claimed::default();
    let noted: WorktreeProgress = {
        let claimed = Arc::clone(&claimed);
        Arc::new(move |event| {
            if let WorktreeEvent::Claimed(path) = event {
                *claimed.lock().unwrap_or_else(PoisonError::into_inner) = Some(path.to_owned());
            }
        })
    };
    let (progress, branched) = noting_branch(Some(noted));
    let made = worktree_base::create_worktree(&creating, &wanted, &settings, Some(&progress)).await;
    let started_at = at.ok().filter(|_| branched.load(Ordering::Relaxed));
    if made.is_err() && cancel.is_cancelled() {
        // Git takes back what it was still making, not a worktree that was
        // already there when the cancel came: in its submodules.
        let claimed = claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(path) = claimed {
            let git = git_for(host, git, &request.thread_id).await;
            let root = Path::new(&project.workspace_root);
            let branch = (request.branch.as_str(), started_at.as_deref());
            remove(host, &git, root, &path, branch).await;
        }
    }
    let made = made.map_err(failed("Unable to create the worktree"))?;
    Ok(Made {
        path: made.path,
        branch: made.ref_name,
        from_origin: base.from_origin,
        left_out: None,
        folder: None,
        started_at,
    })
}

/// The thread asks for itself: the project's commands run for it only while it
/// is in full access.
fn asker_of(request: &WorktreeHandoff) -> Asker {
    Asker::Thread {
        thread: request.thread_id.clone(),
        asked_by: Some(request.thread_id.clone()),
    }
}

async fn task_folder(
    host: &dyn HandoffHost,
    folders: &Services,
    plan: Plan,
    request: &WorktreeHandoff,
    base: &Base,
    cancel: &CancellationToken,
) -> Result<Made, WorktreeToolError> {
    let may_run = host.may_run_project_commands(&request.thread_id).await;
    let creation = Creation {
        plan,
        branch: request.branch.clone(),
        project_start: (base.start.clone(), base.merge_base.clone()),
        base_branch: request.base_ref.clone(),
        start_from_origin: base.wants_origin,
        asker: asker_of(request),
        hooks: may_run,
        cancel: cancel.clone(),
        progress: None,
        on_claimed: None,
        on_repository: None,
    };
    let created = folders.create_task_folder(creation).await;
    let created = created.map_err(failed("Unable to create the worktree"))?;
    // A layout command is handed the branch's name, not the fetched commit.
    let from_origin = !created.laid_out_by_project
        && (base.from_origin || created.repositories_started_from_origin);
    Ok(Made {
        path: created.folder.project_path.clone(),
        branch: created.branch.clone(),
        from_origin,
        left_out: left_out_detail(&created.skipped),
        folder: Some(created),
        started_at: None,
    })
}

/// Takes back what no thread was moved into, and its branch.
async fn take_back(
    host: &dyn HandoffHost,
    folders: Option<&Services>,
    git: &GitDriver,
    request: &WorktreeHandoff,
    project: &HandoffProject,
    made: &Made,
) {
    match (folders, &made.folder) {
        (Some(folders), Some(created)) => {
            if in_use(host, &created.folder.root).await {
                return;
            }
            let hooks = host.may_run_project_commands(&request.thread_id).await;
            let asker = Some(&asker_of(request));
            let (folder, branch) = (&created.folder, &created.branch);
            folders
                .discard_created(folder, branch, &created.made_in, hooks, asker)
                .await;
        }
        _ => {
            let git = git_for(host, git, &request.thread_id).await;
            let root = Path::new(&project.workspace_root);
            let branch = (made.branch.as_str(), made.started_at.as_deref());
            remove(host, &git, root, &made.path, branch).await;
        }
    }
}

/// `performHandoff`. The caller lets one run at a time per thread, and runs it
/// to its end also when the agent goes away: it cancels `cancel` then, which
/// stops the move as long as the thread was not moved. What it made is gone.
pub async fn handoff(
    host: &dyn HandoffHost,
    git: &GitDriver,
    request: &WorktreeHandoff,
    cancel: &CancellationToken,
) -> Result<Value, WorktreeToolError> {
    handoff_in(host, None, git, request, cancel).await
}

/// [`handoff`] by a server that makes task folders.
pub(crate) async fn handoff_in(
    host: &dyn HandoffHost,
    folders: Option<&Services>,
    git: &GitDriver,
    request: &WorktreeHandoff,
    cancel: &CancellationToken,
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
    let plan = match folders {
        Some(folders) => folder_plan(folders, &thread.project_id).await?,
        None => None,
    };
    let is_repository = plan.as_ref().is_none_or(|plan| plan.project_is_repository);
    // Ends the fetch too.
    let until = git.with_cancel(cancel.clone());
    let base = base_of(host, &until, request, &thread, &project, is_repository).await?;
    let made = match (folders, plan) {
        (Some(folders), Some(plan)) => {
            task_folder(host, folders, plan, request, &base, cancel).await?
        }
        _ => single(host, git, request, &project, &base, cancel).await?,
    };

    let delivery = match bind(host, request, &made.branch, &made.path, cancel).await {
        Ok(delivery) => delivery,
        Err(error) => {
            take_back(host, folders, git, request, &project, &made).await;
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
    if let Some(left_out) = &made.left_out {
        note.push(' ');
        note.push_str(left_out);
    }
    Ok(json!({
        "worktreePath": made.path,
        "branch": made.branch,
        "baseRef": base.name,
        "startedFromOrigin": made.from_origin,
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
    cancel: &CancellationToken,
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
    // The last look: moving the thread ends the session, and with it the call.
    // A Stop is recorded before the call is dropped.
    let stopped = match &request.resume_run_id {
        Some(run) => host
            .stop_reached(thread_id, run)
            .await
            .map_err(failed("Unable to see whether the run was stopped"))?,
        None => false,
    };
    if stopped || cancel.is_cancelled() {
        return Err(refused("operation_failed", "The handoff was cancelled."));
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

/// Whether a thread works in `path`, this one included: it may have been moved
/// there by a command that then failed, or another came while git worked. In
/// doubt it does.
async fn in_use(host: &dyn HandoffHost, path: &str) -> bool {
    match host.threads_in(path).await {
        Ok(threads) if threads.is_empty() => false,
        Ok(_) => {
            tracing::warn!(
                path,
                "kept the worktree of a failed handoff: a thread uses it"
            );
            true
        }
        Err(error) => {
            tracing::warn!(%error, path, "kept the worktree of a failed handoff");
            true
        }
    }
}

/// Takes back a worktree that no thread was moved into, and its `branch`: that
/// only when this move made it, at the commit it still points to.
async fn remove(
    host: &dyn HandoffHost,
    git: &GitDriver,
    root: &Path,
    worktree: &str,
    (branch, started_at): (&str, Option<&str>),
) {
    let request = RemoveWorktree {
        cwd: root.into(),
        path: worktree.into(),
        force: true,
        allow_untracked: false,
    };
    // Asked right before the removal.
    if in_use(host, worktree).await {
        return;
    }
    if let Err(error) = git.remove_worktree(&request).await {
        tracing::warn!(%error, worktree, "could not remove the worktree of a failed handoff");
        return;
    }
    // Asked last: what moved on since holds commits, maybe in no other place.
    let Some(started_at) = started_at else { return };
    if still_at(git, &root.to_string_lossy(), branch, started_at).await
        && let Err(error) = git.delete_local_branch(root, branch, true).await
    {
        tracing::warn!(%error, branch, "could not delete the branch of a failed handoff");
    }
}
