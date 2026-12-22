//! `threads.moveWorkspace` (`project/ThreadWorkspaceService.ts`
//! `moveWorkspace`): another project, No project, another folder, or the
//! project's folder found again at another path.
//!
//! No file and no branch is touched: only where the thread works changes, so
//! work that is not committed stays in the folder it is in.

use std::sync::Arc;

use talia_contracts::{
    CommandId, NonBlankString, OrchestrationV2ThreadHandoff as Handoff, TrimmedNonEmptyString,
};
use talia_contracts_rpc::{ProjectMutationProjectUpdate, ThreadWorkspaceDestination as Target};
use talia_kernel::{DispatchError, DispatchOptions, RecordFilter};
use talia_model::{InternalCommand, ProjectId, RecordField, Thread, ThreadId};

use super::{Workspace, because, refused, side_chat};
use crate::error::{Defect, ProjectError};
use crate::managed::Refused;
use crate::paths;

/// Where the thread works now.
#[derive(Debug)]
pub(crate) struct Moved {
    pub project_id: ProjectId,
    pub cwd: String,
}

/// What keeps a thread where it is (`getWorkspaceMoveBlocker`).
#[derive(Clone, Copy)]
enum Blocker {
    Work,
    Checkpoint,
}

fn is_subagent(thread: &Thread) -> bool {
    use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
    thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
}

fn handed_off(thread: &Thread) -> bool {
    matches!(
        thread.handoff.as_ref().and_then(Option::as_ref),
        Some(Handoff::Variant0(_) | Handoff::Variant1(_) | Handoff::Variant2(_))
    )
}

/// The orchestrator's refusals are written for users; what it wraps is not.
fn told(error: &DispatchError, fallback: &str) -> Refused {
    let words = match error {
        DispatchError::Dispatch { cause, .. } | DispatchError::Rejected { cause, .. } => cause
            .as_ref()
            .filter(|cause| !cause.is::<talia_kernel::ReadError>() && !cause.is::<DispatchError>())
            .map(ToString::to_string),
        _ => None,
    };
    because(words.unwrap_or_else(|| fallback.to_owned()), error)
}

impl Workspace {
    async fn blocker(
        &self,
        thread_id: &ThreadId,
        reason: &str,
    ) -> Result<Option<Blocker>, Refused> {
        let reads = self.reads(reason)?;
        let records = reads
            .thread_records(
                thread_id,
                &[RecordField::Runs, RecordField::RuntimeRequests],
                RecordFilter::default(),
            )
            .await
            .map_err(|error| because(reason, &error))?;
        if talia_rules::thread_has_unfinished_work(&records.runs, &records.runtime_requests) {
            return Ok(Some(Blocker::Work));
        }
        self.capture(thread_id, reason).await
    }

    async fn capture(
        &self,
        thread_id: &ThreadId,
        reason: &str,
    ) -> Result<Option<Blocker>, Refused> {
        let pending = self.reads(reason)?.has_unsettled_capture(thread_id).await;
        let pending = pending.map_err(|error| because(reason, &error))?;
        Ok(pending.then_some(Blocker::Checkpoint))
    }

    fn command_id(&self, kind: &str, reason: &str) -> Result<CommandId, Refused> {
        CommandId::new(format!("{kind}:{}", self.managed.uuid()))
            .map_err(|error| because(reason, &error))
    }

    /// Moves of one thread happen one after the other.
    pub async fn move_workspace(
        &self,
        thread_id: &ThreadId,
        target: &Target,
    ) -> Result<Moved, Refused> {
        let _moving = self.moves.lock(thread_id.clone()).await;
        let thread = self.thread(thread_id).await?;
        let Some(thread) = thread.filter(|thread| thread.archived_at.is_none()) else {
            return Err(refused("Thread is unavailable."));
        };
        if is_subagent(&thread) || handed_off(&thread) {
            return Err(refused("This thread cannot change workspace."));
        }
        if side_chat(&thread) && matches!(target, Target::Project(_) | Target::Scratch(_)) {
            return Err(refused("Side chats cannot change projects."));
        }
        let reason = "Could not read the thread's activity.";
        match self.blocker(thread_id, reason).await? {
            Some(Blocker::Work) => {
                return Err(refused(
                    "Finish or stop the thread's current work before moving it.",
                ));
            }
            Some(Blocker::Checkpoint) => {
                return Err(refused(
                    "This thread is still saving a checkpoint. Try again after it finishes.",
                ));
            }
            None => {}
        }
        let project_id =
            match target {
                Target::Scratch(_) => self.managed.ensure_scratch().await.map_err(|error| {
                    refused("Could not open No project.").because(error.defect())
                })?,
                Target::Project(project) => project.project_id.clone(),
                Target::Directory(_) | Target::ProjectDirectory(_) => thread.project_id.clone(),
            };
        let project = self
            .managed
            .project(project_id.as_str())
            .await
            .map_err(|error| because("Could not read the project.", &error))?;
        let Some(project) =
            project.filter(|row| row.deleted_at.is_none() && row.archived_at.is_none())
        else {
            return Err(refused("The destination project is unavailable."));
        };
        let is_scratch = self.managed.is_scratch(project_id.as_str()).await;
        let given = match target {
            Target::Directory(it) => Some(it.path.as_str()),
            Target::ProjectDirectory(it) => Some(it.path.as_str()),
            Target::Project(_) | Target::Scratch(_) => None,
        };
        let given = given.map(|path| paths::expand_home(path, self.managed.projects().home()));
        if given.as_ref().is_some_and(|path| !path.starts_with('/')) {
            return Err(refused("Enter an absolute path on the thread's machine."));
        }
        if let (Target::ProjectDirectory(_), Some(path)) = (target, &given) {
            if is_scratch || thread.worktree_path.is_some() {
                return Err(refused("This thread does not use the project directory."));
            }
            let expected = project.workspace_root.clone();
            let cwd = self
                .repair_project_directory(thread_id, &project_id, &expected, path)
                .await?;
            return Ok(Moved { project_id, cwd });
        }

        let mut worktree = None;
        if let (Target::Directory(_), Some(path)) = (target, &given) {
            let real = tokio::fs::canonicalize(path).await.map_err(|error| {
                because(
                    format!("The destination directory is unavailable: {path}"),
                    &error,
                )
            })?;
            worktree = Some(real.to_string_lossy().into_owned());
        } else if is_scratch {
            if thread.project_id == project_id
                && let Some(existing) = thread.worktree_path.as_ref()
            {
                let existing = existing.as_str();
                match tokio::fs::metadata(existing).await {
                    Ok(found) if found.is_dir() => worktree = Some(existing.to_owned()),
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        let why = format!("Could not check the thread's folder: {existing}");
                        return Err(because(why, &error));
                    }
                }
            }
            if worktree.is_none() {
                let none = "Could not create a No project folder.";
                let made = self
                    .managed
                    .folder_of_thread(
                        project_id.as_str(),
                        thread_id.as_str(),
                        thread.title.as_str(),
                    )
                    .await
                    .map_err(|error| refused(none).because(error.defect()))?;
                worktree = Some(made.ok_or_else(|| refused(none))?);
            }
        }

        let reason = "Could not change the thread's workspace.";
        let text =
            |path: &str| TrimmedNonEmptyString::new(path).map_err(|error| because(reason, &error));
        let command = InternalCommand::ThreadWorkspaceMove {
            command_id: self.command_id("thread-workspace-move", reason)?,
            thread_id: thread_id.clone(),
            project_id: project_id.clone(),
            worktree_path: worktree.as_deref().map(text).transpose()?,
            expected_project_id: thread.project_id.clone(),
            expected_worktree_path: thread
                .worktree_path
                .as_ref()
                .map(NonBlankString::as_str)
                .map(text)
                .transpose()?,
        };
        let Some(dispatcher) = self.ports.dispatcher.get() else {
            return Err(refused(reason));
        };
        dispatcher
            .dispatch(command.into(), DispatchOptions::default())
            .await
            .map_err(|error| told(&error, reason))?;
        if let Some(tasks) = self.ports.tasks.get() {
            let why =
                "The thread moved, but its scheduled tasks could not be updated. Retry the move.";
            tasks
                .move_to_project(std::slice::from_ref(thread_id), &project_id)
                .await
                .map_err(|error| refused(why).because(Defect::of(error.as_ref())))?;
        }
        let cwd = worktree.unwrap_or(project.workspace_root);
        Ok(Moved { project_id, cwd })
    }

    /// The project's folder was renamed or moved: the project follows it, and
    /// the sessions of the threads that work in it end.
    async fn repair_project_directory(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
        expected: &str,
        path: &str,
    ) -> Result<String, Refused> {
        // A capture can still read the project's folders after its thread is
        // archived.
        let reason = "Could not read the project's threads.";
        let users = self.reads(reason)?.folder_users().await;
        let users = users.map_err(|error| because(reason, &error))?;
        let rooted: Vec<_> = users
            .into_iter()
            .filter(|user| {
                user.project_id == *project_id && user.worktree_path.is_none() && !user.is_subagent
            })
            .collect();
        let mut open = Vec::new();
        for user in &rooted {
            let id = &user.thread_id;
            let Some(candidate) = self.thread(id).await? else {
                continue;
            };
            let archived = candidate.archived_at.is_some();
            if !archived {
                open.push(id.clone());
            }
            if id == thread_id {
                continue;
            }
            let title = candidate.title.as_str();
            let reason = format!("Could not read \"{title}\".");
            let blocker = if archived {
                self.capture(id, &reason).await?
            } else {
                self.blocker(id, &reason).await?
            };
            match blocker {
                Some(Blocker::Work) => {
                    return Err(refused(format!(
                        "\"{title}\" is still working in this project. Finish or stop it first."
                    )));
                }
                Some(Blocker::Checkpoint) => {
                    return Err(refused(format!(
                        "\"{title}\" is still saving a checkpoint. Try again after it finishes."
                    )));
                }
                None => {}
            }
        }

        let cwd = self.follow_folder(project_id, expected, path).await?;
        for id in open {
            let reason = "Could not change the thread's workspace.";
            let command = InternalCommand::ThreadWorkspaceMove {
                command_id: self.command_id("repair-project-directory-session", reason)?,
                thread_id: id.clone(),
                project_id: project_id.clone(),
                worktree_path: None,
                expected_project_id: project_id.clone(),
                expected_worktree_path: None,
            };
            let Some(dispatcher) = self.ports.dispatcher.get() else {
                return Err(refused(reason));
            };
            let done = dispatcher
                .dispatch(command.into(), DispatchOptions::default())
                .await;
            if let Err(error) = done {
                tracing::warn!(thread = %id, %error, "thread-workspace.repair-session-detach-failed");
            }
        }
        Ok(cwd)
    }

    /// The project's update with `expectedMissingWorkspaceRoot`: only a folder
    /// that is gone is replaced.
    async fn follow_folder(
        &self,
        project_id: &ProjectId,
        expected: &str,
        path: &str,
    ) -> Result<String, Refused> {
        let reason = "Could not change the project folder.";
        let projects = Arc::clone(self.managed.projects());
        let current = self
            .managed
            .project(project_id.as_str())
            .await
            .map_err(|error| because(reason, &error))?;
        if let Some(current) = current.filter(|row| row.deleted_at.is_none()) {
            let root = current.workspace_root.as_str();
            let present = match tokio::fs::metadata(root).await {
                Ok(found) => found.is_dir(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => {
                    let why = format!("Could not check the project directory: {root}");
                    return Err(because(why, &error));
                }
            };
            if present || root != expected {
                return Err(refused(
                    "The project directory is available. Reopen the thread and try again.",
                ));
            }
        }
        let input: ProjectMutationProjectUpdate = serde_json::from_value(serde_json::json!({
            "type": "project.update",
            "commandId": self.command_id("repair-project-directory", reason)?,
            "projectId": project_id,
            "workspaceRoot": path,
        }))
        .map_err(|error| because(reason, &error))?;
        let updated = projects.update(&input).await.map_err(|error| {
            let words = match &error {
                ProjectError::Invalid { detail, .. } => detail.clone(),
                _ => reason.to_owned(),
            };
            refused(words).because(error.defect())
        })?;
        Ok(updated.workspace_root)
    }
}
