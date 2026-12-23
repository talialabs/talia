//! [`ThreadWorktrees`], behind the agents' worktree tools, on the server's
//! threads, projects and terminals.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_contracts::{
    OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_git::{GitDriver, WorktreeSettings};
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatcher, RecordFilter, ThreadWorktrees, WorktreeHandoff,
    WorktreeToolError,
};
use talia_model::{
    ClientCommand, Command, EventBody, ProjectId, RecordField, RunId, ThreadId, TurnItem,
};
use tokio_util::sync::CancellationToken;

use crate::feature::Shared;
use crate::handoff::{
    HandoffHost, HandoffProject, HandoffThread, Setup, handoff_in, load_project, load_thread,
};
use crate::launches::SetupOf;
use crate::places;
use crate::records;
use crate::scripts;

/// What upstream says when it will not say more.
const UNAVAILABLE: &str = "The operation could not be completed.";

#[derive(Clone)]
pub(crate) struct Worktrees {
    shared: Shared,
    dispatcher: Want<dyn Dispatcher>,
    /// Two handoffs of a thread would leave one worktree without it.
    running: Arc<Mutex<HashSet<ThreadId>>>,
}

/// Holds a thread's place until its handoff is over.
struct Running(Arc<Mutex<HashSet<ThreadId>>>, ThreadId);

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        running.remove(&self.1);
    }
}

impl Worktrees {
    pub fn new(shared: Shared, dispatcher: Want<dyn Dispatcher>) -> Self {
        Self {
            shared,
            dispatcher,
            running: Arc::default(),
        }
    }

    fn git(&self) -> &GitDriver {
        &self.shared.get().workflow.git
    }

    async fn refs_of(&self, folder: &str, query: &Map<String, Value>) -> Result<Value, ()> {
        let mut input = query.clone();
        input.insert("cwd".into(), json!(folder));
        let input = serde_json::from_value(Value::Object(input)).map_err(drop)?;
        let refs = self.shared.get().workflow.list_refs(&input).await;
        serde_json::to_value(refs.map_err(drop)?).map_err(drop)
    }
}

/// `dispatchFailure`: a reason is read, an error of the server's is not.
fn reason(error: &DispatchError) -> String {
    let cut = |text: &str| text.chars().take(1000).collect();
    match error {
        DispatchError::ThreadMoved { .. }
        | DispatchError::SubagentReadOnly { .. }
        | DispatchError::SteerBlockedByQuestion { .. }
        | DispatchError::AboveCeiling { .. }
        | DispatchError::SelectionBusy { .. } => error.to_string(),
        DispatchError::PreviouslyRejected { detail, .. } => cut(detail),
        DispatchError::Dispatch {
            cause: Some(cause), ..
        }
        | DispatchError::Rejected {
            cause: Some(cause), ..
        } if cause.source().is_none() => cut(&cause.to_string()),
        _ => UNAVAILABLE.to_owned(),
    }
}

#[async_trait]
impl HandoffHost for Worktrees {
    async fn thread(&self, thread_id: &ThreadId) -> Result<Option<HandoffThread>, String> {
        let reads = self.shared.get().reads.get().ok_or("no threads to read")?;
        let found = reads.find_thread(thread_id).await;
        let found = found.map_err(|error| error.to_string())?;
        let found = found.filter(|thread| thread.deleted_at.is_none());
        Ok(found.map(|thread| HandoffThread {
            project_id: thread.project_id.clone(),
            worktree_path: thread.worktree_path.as_ref().map(|path| path.to_string()),
            branch: thread.branch.as_ref().map(|branch| branch.to_string()),
            archived: thread.archived_at.is_some(),
        }))
    }

    async fn project(&self, project_id: &ProjectId) -> Result<Option<HandoffProject>, String> {
        let services = self.shared.get();
        let found = records::project(&services.store, project_id.as_str()).await;
        let Some(found) = found.map_err(|error| error.to_string())? else {
            return Ok(None);
        };
        Ok(Some(HandoffProject {
            workspace_root: found.workspace_root,
        }))
    }

    async fn start_from_origin(&self, project_id: &ProjectId) -> bool {
        self.shared.get().starts_from_origin(project_id.as_str())
    }

    async fn worktree_settings(&self, project_folder: &str) -> WorktreeSettings {
        self.shared.get().worktree_settings(project_folder).await
    }

    async fn may_run_project_commands(&self, thread_id: &ThreadId) -> bool {
        let services = self.shared.get();
        let may = services.may_run_project_commands(thread_id, Some(thread_id));
        // A thread that cannot be read might be below full access.
        may.await.unwrap_or(false)
    }

    async fn bind(&self, command: Value, message_id: &str) -> Result<Option<&'static str>, String> {
        let dispatcher = self.dispatcher.get().ok_or(UNAVAILABLE)?;
        let command: ClientCommand = serde_json::from_value(command).map_err(|_| UNAVAILABLE)?;
        let dispatched = dispatcher
            .dispatch(Command::from(command), DispatchOptions::default())
            .await
            .map_err(|error| reason(&error))?;
        let run = dispatched
            .events
            .iter()
            .find_map(|stored| match &stored.event.body {
                EventBody::RunCreated(run) if run.user_message_id.as_str() == message_id => {
                    Some(run)
                }
                _ => None,
            });
        Ok(run.map(|run| {
            if run.status == RunStatus::Queued {
                "queued"
            } else {
                "started"
            }
        }))
    }

    async fn set_up(&self, thread_id: &ThreadId, project_id: &ProjectId, worktree: &str) -> Setup {
        let setup = SetupOf {
            services: &self.shared,
            thread: thread_id,
            project: project_id,
            worktree,
            asked_by: Some(thread_id.clone()),
            terminal: &Mutex::default(),
        };
        match setup.start(None).await {
            Ok(Some((script, _))) => Setup::Started {
                terminal: scripts::terminal_id(&script),
                script: script.name.to_string(),
            },
            Ok(None) => Setup::NoScript,
            Err(error) => {
                tracing::warn!(%error, %thread_id, "worktree handoff setup script failed");
                Setup::Failed(error.to_string())
            }
        }
    }

    async fn threads_in(&self, path: &str) -> Result<Vec<String>, String> {
        let found = places::threads_in(&self.shared.get().store, path).await;
        found.map_err(|error| error.to_string())
    }

    async fn stop_reached(&self, thread_id: &ThreadId, run: &RunId) -> Result<bool, String> {
        let reads = self.shared.get().reads.get().ok_or("no threads to read")?;
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_run_id: Some(run.clone()),
            ..RecordFilter::default()
        };
        let found = reads.thread_records(thread_id, &[RecordField::TurnItems], filter);
        let found = found.await.map_err(|error| error.to_string())?;
        Ok(found.turn_items.iter().any(|item| {
            matches!(item, TurnItem::RunInterruptRequest(mark) if mark.status != ItemStatus::Cancelled)
        }))
    }

    fn refresh(&self, worktree: &str) {
        let (broadcaster, folder) = (self.shared.get().broadcaster.clone(), worktree.to_owned());
        tokio::spawn(async move {
            if let Err(error) = broadcaster.refresh_local_status(&folder).await {
                tracing::warn!(%error, "could not read the status of a new worktree");
            }
        });
    }
}

#[async_trait]
impl ThreadWorktrees for Worktrees {
    async fn handoff(&self, request: WorktreeHandoff) -> Result<Value, WorktreeToolError> {
        let thread_id = request.thread_id.clone();
        let first = {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            running.insert(thread_id.clone())
        };
        if !first {
            return Err(WorktreeToolError {
                code: "handoff_in_progress",
                message: format!(
                    "A worktree handoff is already in progress for thread '{thread_id}'."
                ),
            });
        }
        let place = Running(Arc::clone(&self.running), thread_id);
        let host = self.clone();
        // A dropped call (the person pressed Stop) cancels the move. The work
        // itself is not dropped: it takes back what it made, and moving the
        // thread ends the agent's session, and with it the call.
        let cancel = CancellationToken::new();
        let dropped = cancel.clone().drop_guard();
        let work = tokio::spawn(async move {
            let _place = place;
            let folders = Some(host.shared.get());
            handoff_in(&host, folders, host.git(), &request, &cancel).await
        });
        let done = work.await;
        dropped.disarm();
        done.unwrap_or_else(|_| {
            Err(WorktreeToolError {
                code: "operation_failed",
                message: UNAVAILABLE.to_owned(),
            })
        })
    }

    async fn status(&self, thread_id: &ThreadId) -> Result<Value, WorktreeToolError> {
        let thread = load_thread(self, thread_id).await?;
        let project = load_project(self, thread_id, &thread.project_id).await?;
        let from_origin = self.start_from_origin(&thread.project_id).await;
        // The record follows HEAD only while someone watches; ask git.
        let checked_out = match &thread.worktree_path {
            Some(path) => {
                let branch = self.git().current_branch(Path::new(path)).await;
                branch.ok().flatten()
            }
            None => None,
        };
        if let Some(path) = &thread.worktree_path
            && checked_out.is_some()
            && checked_out != thread.branch
        {
            self.refresh(path);
        }
        Ok(json!({
            "attached": thread.worktree_path.is_some(),
            "worktreePath": thread.worktree_path,
            "branch": checked_out.or(thread.branch),
            "projectWorkspaceRoot": project.workspace_root,
            "defaultStartFromOrigin": from_origin,
        }))
    }

    async fn refs(
        &self,
        thread_id: &ThreadId,
        query: Map<String, Value>,
    ) -> Result<Value, WorktreeToolError> {
        let thread = load_thread(self, thread_id).await?;
        let project = load_project(self, thread_id, &thread.project_id).await?;
        let root = project.workspace_root.as_str();
        // Cleanup removes a worktree but keeps its path on the thread.
        if let Some(path) = thread.worktree_path.as_deref().filter(|path| *path != root)
            && tokio::fs::try_exists(path).await.unwrap_or(false)
            && let Ok(refs) = self.refs_of(path, &query).await
            && refs["isRepo"] == true
        {
            return Ok(refs);
        }
        self.refs_of(root, &query)
            .await
            .map_err(|()| WorktreeToolError {
                code: "orchestration_error",
                message: UNAVAILABLE.to_owned(),
            })
    }
}
