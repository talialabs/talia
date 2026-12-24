//! Turning the folder of a No project thread into a project
//! (`project/ThreadWorkspaceService.ts` `promote`), and what the orchestrator
//! decides for each thread that goes with it (`thread.project.adopt-folder`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use talia_app::Want;
use talia_contracts::CommandId;
use talia_contracts_rpc::ProjectMutationProjectCreate;
use talia_kernel::{
    CommandHandler, Decide, DispatchError, DispatchOptions, Dispatcher, ImportedWork, KeyedLocks,
    Reads, RecordFilter, ThreadTasks,
};
use talia_model::{
    Command, EventBody, EventDraft, InternalCommand, ProjectId, RecordField, Thread, ThreadId,
};

mod moves;

use crate::error::{Defect, ProjectError};
use crate::managed::{Managed, Refused};
use crate::paths;
use crate::service::Projects;

/// What the promotion reads and calls. All are wanted: without one of them the
/// call fails with its step's message.
#[derive(Clone)]
pub(crate) struct Ports {
    pub reads: Want<dyn Reads>,
    pub dispatcher: Want<dyn Dispatcher>,
    pub tasks: Want<dyn ThreadTasks>,
    pub imported: Want<dyn ImportedWork>,
}

/// `ThreadWorkspaceError`.
fn refused(reason: impl Into<String>) -> Refused {
    Refused::new("ThreadWorkspaceError", reason)
}

fn because(reason: impl Into<String>, error: &dyn std::error::Error) -> Refused {
    refused(reason).because(Defect::of(error))
}

fn no_folder() -> Refused {
    refused("Only a No project thread with its own folder can become a project.")
}

fn side_chat(thread: &Thread) -> bool {
    thread.lineage.side_chat.flatten() == Some(true)
}

fn same_folder(left: &str, right: &str) -> bool {
    let normal = |path: &str| {
        let path = talia_prims::js::trim(path);
        match path.trim_end_matches('/') {
            "" => path.to_owned(),
            cut => cut.to_owned(),
        }
    };
    normal(left) == normal(right)
}

async fn real_path(path: &str) -> String {
    tokio::fs::canonicalize(path)
        .await
        .ok()
        .and_then(|real| real.into_os_string().into_string().ok())
        .unwrap_or_else(|| path.to_owned())
}

pub(crate) struct Workspace {
    pub managed: Arc<Managed>,
    pub ports: Ports,
    moves: KeyedLocks<ThreadId>,
}

impl Workspace {
    pub fn new(managed: Arc<Managed>, ports: Ports) -> Self {
        Self {
            managed,
            ports,
            moves: KeyedLocks::default(),
        }
    }

    fn reads(&self, reason: &str) -> Result<Arc<dyn Reads>, Refused> {
        self.ports
            .reads
            .get()
            .cloned()
            .ok_or_else(|| refused(reason))
    }

    async fn thread(&self, id: &ThreadId) -> Result<Option<Thread>, Refused> {
        let reason = "Could not read the thread.";
        let thread = self.reads(reason)?.find_thread(id).await;
        Ok(thread
            .map_err(|error| because(reason, &error))?
            .filter(|thread| thread.deleted_at.is_none()))
    }

    /// The threads of the No project project that work in `folder`, without
    /// side chats: the active ones first, each part oldest first.
    async fn others_in(&self, folder: &str) -> Result<Vec<Thread>, Refused> {
        let reason = "Could not read the threads in this folder.";
        let users = self.reads(reason)?.folder_users().await;
        let users = users.map_err(|error| because(reason, &error))?;
        let mut found = Vec::new();
        for user in users {
            let here = user
                .worktree_path
                .as_deref()
                .is_some_and(|path| same_folder(path, folder));
            if !here {
                continue;
            }
            let Some(thread) = self.thread(&user.thread_id).await? else {
                continue;
            };
            if !side_chat(&thread) && self.managed.is_scratch(thread.project_id.as_str()).await {
                found.push(thread);
            }
        }
        found.sort_by(|left, right| {
            (
                left.archived_at.is_some(),
                left.updated_at,
                left.id.as_str(),
            )
                .cmp(&(
                    right.archived_at.is_some(),
                    right.updated_at,
                    right.id.as_str(),
                ))
        });
        Ok(found)
    }

    async fn check_idle(&self, thread: &Thread) -> Result<(), Refused> {
        let title = thread.title.as_str();
        let reason = format!("Could not read \"{title}\".");
        let records = self
            .reads(&reason)?
            .thread_records(
                &thread.id,
                &[RecordField::Runs, RecordField::RuntimeRequests],
                RecordFilter::default(),
            )
            .await
            .map_err(|error| because(reason, &error))?;
        if talia_rules::thread_has_unfinished_work(&records.runs, &records.runtime_requests) {
            return Err(refused(format!(
                "\"{title}\" is still working. Finish or stop it first."
            )));
        }
        Ok(())
    }

    /// The project of the folder: the one that has it, or a new one.
    async fn project_of(&self, title: &str, folder: &str) -> Result<ProjectId, Refused> {
        let reason = "Could not create the project.";
        let id = self.managed.uuid();
        let input: ProjectMutationProjectCreate = serde_json::from_value(json!({
            "type": "project.create",
            "commandId": format!("scratch-promotion-project:{id}"),
            "projectId": id,
            "title": title,
            "workspaceRoot": folder,
        }))
        .map_err(|error| because(reason, &error))?;
        let project = match self.managed.projects().bootstrap(&input).await {
            Ok(done) => done.project.project_id,
            // Bootstrap reads before it locks; a racing create names the winner.
            Err(ProjectError::Conflict {
                conflicting_project_id,
                ..
            }) => conflicting_project_id,
            Err(error) => return Err(refused(reason).because(error.defect())),
        };
        ProjectId::new(project).map_err(|error| because(reason, &error))
    }

    /// Makes the folder of a No project thread a project and moves the threads
    /// that work in it there. Running it again finishes a move that stopped.
    pub async fn promote(&self, thread_id: &ThreadId) -> Result<ProjectId, Refused> {
        let thread = self
            .thread(thread_id)
            .await?
            .ok_or_else(|| refused("Thread not found."))?;
        if side_chat(&thread) {
            return Err(refused("Side chats cannot change projects."));
        }
        let project = self
            .managed
            .project(thread.project_id.as_str())
            .await
            .map_err(|error| because("Could not read the thread's project.", &error))?;
        let folder = thread
            .worktree_path
            .as_ref()
            .map(|path| path.to_string())
            .or_else(|| project.as_ref().map(|row| row.workspace_root.clone()));
        let scratch_root = self.managed.scratch_root().await;
        let is_scratch = self.managed.is_scratch(thread.project_id.as_str()).await;
        // A thread whose project is its folder already is one of an earlier call.
        let promoted = !is_scratch
            && project.is_some()
            && project.as_ref().map(|row| row.workspace_root.as_str()) == folder.as_deref();
        let (Some(folder), Some(scratch_root)) = (folder, scratch_root) else {
            return Err(no_folder());
        };
        let parent = real_path(&paths::resolve(&folder, "..")).await;
        let mut below = parent == real_path(&scratch_root).await;
        // Imported threads have their folders in the other server's home.
        if !below && let Some(home) = self.ports.imported.get().and_then(|it| it.home()) {
            below = parent == real_path(&home.join("scratch").to_string_lossy()).await;
        }
        if !below || !(is_scratch || promoted) {
            return Err(no_folder());
        }

        let mut others = self.others_in(&folder).await?;
        let title = thread.title.as_str().to_owned();
        let mut moving = Vec::new();
        if is_scratch {
            others.retain(|other| other.id != thread.id);
            moving.push(thread);
        }
        moving.extend(others);
        for thread in &moving {
            self.check_idle(thread).await?;
        }

        let project_id = self.project_of(&title, &folder).await?;
        let reason = "Could not move the thread's scheduled tasks.";
        if let Some(tasks) = self.ports.tasks.get() {
            let ids: Vec<ThreadId> = moving.iter().map(|thread| thread.id.clone()).collect();
            tasks
                .move_to_project(&ids, &project_id)
                .await
                .map_err(|error| refused(reason).because(Defect::of(error.as_ref())))?;
        }
        for thread in &moving {
            self.adopt(thread, &project_id).await?;
        }
        Ok(project_id)
    }

    async fn adopt(&self, thread: &Thread, project_id: &ProjectId) -> Result<(), Refused> {
        let title = thread.title.as_str();
        let reason = format!("Could not move \"{title}\". Try again.");
        let command_id = CommandId::new(format!("scratch-promotion:{}", self.managed.uuid()))
            .map_err(|error| because(reason.as_str(), &error))?;
        let command = InternalCommand::ThreadProjectAdoptFolder {
            command_id,
            thread_id: thread.id.clone(),
            project_id: project_id.clone(),
        };
        let Some(dispatcher) = self.ports.dispatcher.get() else {
            return Err(refused(reason));
        };
        dispatcher
            .dispatch(command.into(), DispatchOptions::default())
            .await
            .map_err(|error| because(reason, &error))?;
        Ok(())
    }
}

/// Decides `thread.project.adopt-folder` (`Orchestrator.ts`
/// `dispatchThreadProjectAdoptFolder`): the thread changes project and keeps
/// working in the same folder.
pub(crate) struct AdoptFolder(pub Arc<Projects>);

#[async_trait]
impl CommandHandler for AdoptFolder {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let fail = |cx: &Decide<'_>, why: String| cx.fail(command, talia_kernel::cause(why));
        let adopt = match command {
            Command::Internal(internal) => match internal.as_ref() {
                InternalCommand::ThreadProjectAdoptFolder {
                    thread_id,
                    project_id,
                    ..
                } => Some((thread_id, project_id)),
                _ => None,
            },
            _ => None,
        };
        let Some((thread_id, project_id)) = adopt else {
            return Err(fail(cx, "not a command of the projects".to_owned()));
        };
        let records = cx
            .reads
            .thread_records(
                thread_id,
                &[RecordField::Runs, RecordField::RuntimeRequests],
                RecordFilter::default(),
            )
            .await
            .map_err(|error| cx.fail(command, talia_kernel::cause(error)))?;
        let thread = records.thread;
        let refuse = |why: String| format!("Thread {thread_id} {why}");
        if thread.deleted_at.is_some() {
            return Err(fail(cx, refuse("is deleted.".to_owned())));
        }
        if side_chat(&thread) {
            let why = "is a side chat and cannot change projects.".to_owned();
            return Err(fail(cx, refuse(why)));
        }
        if talia_rules::thread_has_unfinished_work(&records.runs, &records.runtime_requests) {
            let why = "still has work in progress. Finish or stop it first.".to_owned();
            return Err(fail(cx, refuse(why)));
        }
        let row = |id: String| async move { self.0.row(&id).await.map_err(talia_kernel::cause) };
        let current = row(thread.project_id.to_string())
            .await
            .map_err(|error| cx.fail(command, error))?;
        let target = row(project_id.to_string())
            .await
            .map_err(|error| cx.fail(command, error))?;
        let Some(target) = target.filter(|row| row.deleted_at.is_none()) else {
            let why = format!("cannot move to missing project {project_id}.");
            return Err(fail(cx, refuse(why)));
        };
        // It lands in the project's root, so the move must not change where it
        // works.
        let folder = thread
            .worktree_path
            .as_ref()
            .map(|path| path.to_string())
            .or_else(|| current.map(|row| row.workspace_root));
        if folder.as_deref() != Some(target.workspace_root.as_str()) {
            let why = format!("does not work in {}.", target.workspace_root);
            return Err(fail(cx, refuse(why)));
        }
        let now = cx.now();
        let mut updated = thread;
        updated.project_id = project_id.clone();
        updated.worktree_path = None;
        updated.updated_at = now;
        let instance = updated.provider_instance_id.clone();
        let body = EventBody::ThreadMetadataUpdated(Box::new(updated));
        cx.emit(EventDraft::new(thread_id.clone(), now, body).instance(instance));
        Ok(())
    }
}
