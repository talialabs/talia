//! Whether a file restore can reach only the work of its own thread
//! (`CheckpointRestoreSafety.ts`). A checkpoint restores a whole checkout.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use talia_app::Want;
use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom, OrchestrationV2CreationSource as Source,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2ShellThreadStatus as ShellStatus, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2SubagentStatus as SubagentStatus,
};
use talia_kernel::{
    Cause, FolderUser, ImportedWork, ProjectFolders, Reads, RecordFilter, ThreadShells,
    ThreadTaskFolder, cause,
};
use talia_model::*;

/// What tool calls that can change files are stored as.
const TOOLS: [&str; 3] = ["command_execution", "file_change", "dynamic_tool"];

#[derive(Clone)]
pub(crate) struct Isolation {
    pub reads: Arc<dyn Reads>,
    /// Without it every other thread in the folder counts as working there.
    pub shells: Want<dyn ThreadShells>,
    /// Without it nobody knows where the threads without a worktree work.
    pub projects: Want<dyn ProjectFolders>,
    /// Whether threads of another server can work there too.
    pub imported: Want<dyn ImportedWork>,
}

impl Isolation {
    /// `task`: the task folder of the thread, whose worktrees are restored too.
    pub async fn holds(
        &self,
        thread: &Thread,
        scope: &CheckpointScope,
        task: Option<&ThreadTaskFolder>,
    ) -> Result<bool, Cause> {
        let Some(worktree) = &thread.worktree_path else {
            return Ok(false);
        };
        let folder = resolve(&scope.cwd).await.map_err(cause)?;
        if folder != resolve(worktree).await.map_err(cause)? {
            return Ok(false);
        }
        let mut restored = vec![folder];
        for worktree in task.iter().flat_map(|task| &task.worktrees) {
            restored.push(resolve(worktree).await.map_err(cause)?);
        }
        // What the server that was imported from does there cannot be seen from
        // here, so it always may be working. Also in a thread made since.
        if let Some(imported) = self.imported.get() {
            let names = restored.iter().map(PathBuf::as_path);
            let mut names = names.chain([Path::new(worktree.as_str())]);
            if names.any(|name| imported.has_folder(name)) {
                return Ok(false);
            }
        }
        let users = self.reads.folder_users().await.map_err(cause)?;
        // Only threads in exactly this worktree can have an excuse.
        let here = |user: &&FolderUser| {
            user.worktree_path.as_deref() == Some(worktree.as_str()) && user.thread_id != thread.id
        };
        let ids: Vec<_> = { users.iter().filter(here) }
            .map(|user| user.thread_id.clone())
            .collect();
        let shells = match self.shells.get() {
            Some(shells) if !ids.is_empty() => shells.thread_shells(&ids).await?,
            _ => Vec::new(),
        };
        let mut checked = HashSet::new();
        for user in users.iter().filter(|user| user.thread_id != thread.id) {
            if let Some(shell) = shells.iter().find(|shell| shell.id == user.thread_id) {
                let ancestors = tasks_up_to(&thread.id, user, &users);
                if self.has_stopped(shell, ancestors.as_deref()).await? {
                    continue;
                }
            }
            let mut paths: Vec<String> = user.worktree_path.iter().cloned().collect();
            paths.extend(user.other_folders.iter().cloned());
            if user.worktree_path.is_none() {
                let root = match self.projects.get() {
                    Some(projects) => {
                        projects
                            .workspace_root_also_deleted(&user.project_id)
                            .await?
                    }
                    None => None,
                };
                let Some(root) = root else { return Ok(false) };
                paths.push(root);
            }
            for path in paths {
                if !checked.insert(path.clone()) {
                    continue;
                }
                let other = resolve(&path).await.map_err(cause)?;
                let meets = |own: &PathBuf| other.starts_with(own) || own.starts_with(&other);
                if restored.iter().any(meets) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    async fn records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, Cause> {
        let read = self.reads.thread_records(thread_id, fields, filter);
        read.await.map_err(cause)
    }

    /// A thread in the same worktree that has done all it will do there: a side
    /// chat that only answered, or a task whose work is over
    /// (`isStoppedPeer`). `ancestors`: the threads whose task it is, up to the
    /// one that is restored.
    async fn has_stopped(
        &self,
        shell: &ThreadShell,
        ancestors: Option<&[ThreadId]>,
    ) -> Result<bool, Cause> {
        if shell.active_run_id.is_some() {
            return Ok(false);
        }
        if shell.lineage.side_chat == Some(Some(true)) {
            let filter = RecordFilter {
                turn_item_types: Some(TOOLS.to_vec()),
                ..RecordFilter::default()
            };
            let found = self.records(&shell.id, &[RecordField::TurnItems], filter);
            if found.await?.turn_items.is_empty() {
                return Ok(true);
            }
        }
        let (Some(ancestors), Some(parent), Some(ForkedFrom::Node(task))) = (
            ancestors,
            &shell.lineage.parent_thread_id,
            &shell.forked_from,
        ) else {
            return Ok(false);
        };
        let runs = self.records(&shell.id, &[RecordField::Runs], RecordFilter::default());
        let runs = runs.await?.runs;
        let unfinished = |run: &Run| {
            matches!(
                run.status,
                RunStatus::Queued
                    | RunStatus::Preparing
                    | RunStatus::Starting
                    | RunStatus::Running
                    | RunStatus::Waiting
            )
        };
        // A subagent of the agent itself can have no runs; that it ended is only
        // in its parent's record of the task.
        let native = shell.creation_source == Source::Provider;
        let ended = match shell.status {
            ShellStatus::Idle(_) => native && runs.is_empty(),
            // Not `failed`: such a session can still write.
            ShellStatus::OrchestrationV2RunStatus(status) => matches!(
                status,
                RunStatus::Completed | RunStatus::Interrupted | RunStatus::Cancelled
            ),
        };
        if !ended || is_live(shell) || runs.iter().any(unfinished) {
            return Ok(false);
        }
        let filter = RecordFilter {
            subagent_ids: Some(vec![task.node_id.clone()]),
            ..RecordFilter::default()
        };
        let found = self.records(parent, &[RecordField::Subagents], filter);
        let found = found.await?.subagents;
        let origin = if native {
            Origin::ProviderNative
        } else {
            Origin::AppOwned
        };
        let task = found.iter().find(|found| {
            found.id == task.node_id && found.child_thread_id.as_ref() == Some(&shell.id)
        });
        let Some(task) = task.filter(|task| task.origin == origin) else {
            return Ok(false);
        };
        match task.status {
            SubagentStatus::Completed if !native => return Ok(true),
            SubagentStatus::Completed | SubagentStatus::Interrupted | SubagentStatus::Cancelled => {
            }
            _ => return Ok(false),
        }
        Ok(!self.has_open_work(shell).await? && !self.left_work(ancestors, task).await?)
    }

    /// A row without runs does not show background work, and a stop can leave a
    /// tool running.
    async fn has_open_work(&self, shell: &ThreadShell) -> Result<bool, Cause> {
        let filter = RecordFilter {
            turn_item_types: Some([&TOOLS[..], &["subagent"]].concat()),
            turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::ProviderThreads, RecordField::TurnItems];
        let found = self.records(&shell.id, &fields, filter).await?;
        let works = |thread: &ProviderThread| {
            thread.status == ProviderThreadStatus::Active
                || !thread.pending_background_tasks.is_empty()
        };
        Ok(!found.turn_items.is_empty() || found.provider_threads.iter().any(works))
    }

    /// Claude can keep the background commands of a task in the session of a
    /// thread above it, without saying whose they are.
    async fn left_work(&self, ancestors: &[ThreadId], task: &Subagent) -> Result<bool, Cause> {
        for ancestor in ancestors {
            let fields = [RecordField::ProviderThreads];
            let found = self.records(ancestor, &fields, RecordFilter::default());
            if found.await?.provider_threads.iter().any(|thread| {
                thread.provider_instance_id == task.provider_instance_id
                    && !thread.pending_background_tasks.is_empty()
            }) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// `isLiveSubagentShell`.
fn is_live(shell: &ThreadShell) -> bool {
    matches!(shell.activity_run_status, Some(Some(_)))
        || shell.pending_runtime_request.is_some()
        || !shell.pending_background_tasks.is_empty()
}

/// The threads from the parent of `user` to `top`, when every one on the way is
/// a task of the next.
fn tasks_up_to(top: &ThreadId, user: &FolderUser, users: &[FolderUser]) -> Option<Vec<ThreadId>> {
    let by_id: HashMap<_, _> = users.iter().map(|user| (&user.thread_id, user)).collect();
    let mut ancestors = Vec::new();
    let mut seen = HashSet::new();
    let mut at = user;
    while at.is_subagent && seen.insert(&at.thread_id) {
        let parent = at.parent_thread_id.as_ref()?;
        ancestors.push(parent.clone());
        if parent == top {
            return Some(ancestors);
        }
        at = by_id.get(parent)?;
    }
    None
}

/// The real path of a folder that need not exist: storage cleanup may have
/// removed a worktree.
async fn resolve(path: &str) -> io::Result<PathBuf> {
    let path = normal(&std::path::absolute(path)?);
    let mut at = path.as_path();
    loop {
        match tokio::fs::canonicalize(at).await {
            Ok(real) => {
                let rest = path.strip_prefix(at).unwrap_or(Path::new(""));
                // Joining an empty path would add a slash.
                return Ok(real.components().chain(rest.components()).collect());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        match at.parent() {
            Some(parent) => at = parent,
            None => return Ok(path),
        }
    }
}

/// Without `.` and `..`, by the text alone, as `path.resolve` does.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}
