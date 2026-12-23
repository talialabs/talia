//! Where a launched thread works (`resolveClientWorkspaceStrategy` and the
//! checks before a launch, `ThreadLaunchService.ts:2024-2067`).

use serde_json::json;
use talia_contracts::{
    OrchestrationV2ThreadLaunchInput as LaunchInput,
    OrchestrationV2ThreadLaunchInputWorkspaceStrategy as WireStrategy,
    OrchestrationV2ThreadLaunchInputWorkspaceStrategyWorktree as WireWorktree,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
    OrchestrationV2ThreadLaunchWorkspaceStrategyExistingWorktree as ExistingWorktree,
    OrchestrationV2ThreadLaunchWorkspaceStrategyRoot as Root,
    OrchestrationV2ThreadLaunchWorkspaceStrategyWorktree as Worktree, TrimmedNonEmptyString, lit,
};
use talia_kernel::{ReceiptStatus, WantedWorktree, WorktreeRefusal, cause};
use talia_model::{CommandId, Thread, Timestamp};

use crate::error::LaunchError;
use crate::launch::Launcher;

pub(crate) const NO_WORKTREE: &str =
    "New worktrees are not available on this server yet. Choose the project folder.";

pub(crate) struct Checked {
    pub strategy: WorkspaceStrategy,
    /// When this server began to look for the base the client did not name.
    pub project_check_started_at: Option<Timestamp>,
    /// Set when the server launches by itself, not for a client.
    pub server: Option<ServerFields>,
}

/// What only the server says of a launch. A client's is the user's.
pub(crate) struct ServerFields {
    pub created_by: talia_contracts::OrchestrationV2Actor,
    /// Set for a scheduled task's launch.
    pub scheduled_task_id: Option<String>,
    /// The thread whose agent asked for the launch.
    pub sender_thread_id: Option<talia_model::ThreadId>,
    /// The tool switches the new thread starts with.
    pub tool_overrides: Option<serde_json::Value>,
    /// What a launch for a linked environment stores.
    pub link: talia_kernel::LinkedLaunch,
    /// Whether the title is one somebody chose, which no model replaces.
    pub title_renamed: bool,
    /// The schema of the result the first message asks for.
    pub output_schema: Option<serde_json::Value>,
    /// The run and step of the workflow whose agent step makes the thread.
    pub workflow_run: Option<serde_json::Value>,
    /// The pull request the new thread is to review.
    pub review_pull_request: Option<serde_json::Value>,
}

pub(crate) fn branch(strategy: &WorkspaceStrategy) -> Option<&str> {
    let branch = match strategy {
        WorkspaceStrategy::Root(root) => &root.branch,
        WorkspaceStrategy::ExistingWorktree(existing) => &existing.branch,
        WorkspaceStrategy::Worktree(worktree) => &worktree.branch,
    };
    branch.as_ref()?.as_ref().map(|name| name.as_str())
}

pub(crate) fn wanted(worktree: &Worktree) -> WantedWorktree {
    let repositories = worktree.repositories.as_ref().and_then(Option::as_ref);
    WantedWorktree {
        base_ref: worktree.base_ref.to_string(),
        branch: worktree.branch.as_ref().and_then(|name| {
            let name = name.as_ref()?;
            Some(name.to_string())
        }),
        start_from_origin: worktree.start_from_origin == Some(Some(true)),
        repositories: repositories.map(|all| all.iter().map(|it| it.path.to_string()).collect()),
        discovered_optional: worktree.discovered_optional == Some(Some(true)),
        uncapped: false,
        project_check_started_at: None,
        asked_by: None,
        reused: None,
    }
}

/// A retry prepares the workspace the accepted launch asked for, not its own,
/// whose defaults may have changed. It must not unbind a worktree the thread
/// has taken since.
pub(crate) fn of_retry(
    asked: WorkspaceStrategy,
    accepted: Option<WorkspaceStrategy>,
    thread: &Thread,
) -> WorkspaceStrategy {
    let bound = thread.worktree_path.as_ref();
    let bound = bound.and_then(|path| TrimmedNonEmptyString::new(path.as_str()).ok());
    match (accepted.unwrap_or(asked), bound) {
        (WorkspaceStrategy::Root(root), Some(path)) => {
            WorkspaceStrategy::ExistingWorktree(ExistingWorktree {
                r#type: lit::ExistingWorktree,
                worktree_path: path,
                branch: root.branch,
            })
        }
        (strategy, _) => strategy,
    }
}

impl Launcher {
    /// `scheduled` is a scheduled task's run, for which nobody is there to
    /// choose repositories.
    pub(crate) async fn checked_strategy(
        &self,
        input: &LaunchInput,
        scheduled: bool,
    ) -> Result<Checked, LaunchError> {
        let of = |strategy| {
            Ok(Checked {
                strategy,
                project_check_started_at: None,
                server: None,
            })
        };
        let worktree = match input.workspace_strategy.clone() {
            WireStrategy::OrchestrationV2ThreadLaunchWorkspaceStrategyRoot(root) => {
                return of(WorkspaceStrategy::Root(root));
            }
            WireStrategy::OrchestrationV2ThreadLaunchWorkspaceStrategyExistingWorktree(it) => {
                return of(WorkspaceStrategy::ExistingWorktree(it));
            }
            WireStrategy::Worktree(worktree) => worktree,
        };
        // The No project folder holds no repository: a worktree asked for there
        // is a launch into the thread's own folder.
        if let Some(scratch) = self.scratch()
            && scratch.is_scratch_project(&input.project_id).await
        {
            return of(WorkspaceStrategy::Root(Root {
                r#type: lit::Root,
                branch: None,
            }));
        }
        let services = self.services();
        let Some(worktrees) = services.worktrees.get() else {
            return Err(LaunchError::Unbuilt(NO_WORKTREE));
        };
        let started_at = worktree
            .base_ref
            .is_none()
            .then(|| services.env.get().now());
        let project_id = &input.project_id;
        let names_repositories = worktree.repositories.iter().flatten().flatten().count() > 0;
        let base = match &worktree.base_ref {
            Some(base) if names_repositories => Some(base.clone()),
            base => {
                if worktrees.is_plain_folder(project_id).await {
                    if !names_repositories && !worktrees.has_task_folder(project_id).await {
                        return of(WorkspaceStrategy::Root(Root {
                            r#type: lit::Root,
                            branch: None,
                        }));
                    }
                    let plain = worktree.plain_project_base_ref.clone();
                    base.clone().or(plain).or_else(head)
                } else {
                    base.clone()
                }
            }
        };
        let base = match base {
            Some(base) => base,
            None if self.was_accepted(input).await => {
                let plain = worktree.plain_project_base_ref.clone();
                plain
                    .or_else(head)
                    .ok_or(LaunchError::Unbuilt(NO_WORKTREE))?
            }
            None => {
                return Err(LaunchError::Refused(WorktreeRefusal {
                    name: "ThreadLaunchBaseRefRequiredError",
                    message: "Select a base branch before sending in New worktree mode.".to_owned(),
                    cause: None,
                }));
            }
        };
        let WireWorktree {
            r#type,
            branch,
            start_from_origin,
            repositories,
            discovered_optional,
            ..
        } = worktree;
        let worktree = Worktree {
            r#type,
            base_ref: base,
            branch,
            start_from_origin,
            repositories,
            discovered_optional,
        };
        // The retry of an accepted launch only repeats its answer.
        let receipt = self.receipt(&input.command_id).await.unwrap_or(None);
        if receipt.is_none_or(|receipt| receipt.status != ReceiptStatus::Accepted) {
            let mut asked = wanted(&worktree);
            asked.uncapped = scheduled;
            { worktrees.check(project_id, &asked).await }.map_err(LaunchError::Refused)?;
        }
        Ok(Checked {
            strategy: WorkspaceStrategy::Worktree(worktree),
            project_check_started_at: started_at,
            server: None,
        })
    }

    /// Whether this launch was accepted before. Its base is on record then.
    async fn was_accepted(&self, input: &LaunchInput) -> bool {
        let reuse = input.reuse_existing_thread.flatten() == Some(true);
        let (command_id, kind) = if reuse {
            let id = CommandId::new(format!("{}:initial-message", input.command_id));
            (id.map_err(cause), "message.dispatch")
        } else {
            (Ok(input.command_id.clone()), "thread.create")
        };
        let Ok(command_id) = command_id else {
            return false;
        };
        let Ok(Some(receipt)) = self.receipt(&command_id).await else {
            return false;
        };
        let thread_id = input.thread_id.as_ref().and_then(Option::as_ref);
        receipt.status == ReceiptStatus::Accepted
            && receipt.command_type == kind
            && thread_id.is_none_or(|id| *id == receipt.thread_id)
    }
}

fn head() -> Option<talia_contracts::GitRefName> {
    serde_json::from_value(json!("HEAD")).ok()
}
