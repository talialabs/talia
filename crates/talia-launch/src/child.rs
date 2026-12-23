//! The preparation of a run that something else committed, such as a delegated
//! task that works in a worktree of its own (`ThreadLaunchService.ts:1919-2027`,
//! `prepareRun`).

use async_trait::async_trait;
use talia_contracts::{
    GitRefName, OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
    OrchestrationV2ThreadLaunchWorkspaceStrategyExistingWorktree as ExistingWorktree,
    TrimmedNonEmptyString, lit,
};
use talia_kernel::{MadeWorktree, RunPreparations, WantedWorktree};
use talia_model::*;

use crate::launch::Launcher;
use crate::prepare::Preparation;

#[async_trait]
impl RunPreparations for Launcher {
    async fn prepare_run(&self, command_id: &CommandId, thread_id: &ThreadId, run_id: &RunId) {
        let records = match self.records(thread_id, &[RecordField::Runs]).await {
            Ok(records) => records,
            Err(error) => {
                // Without its thread there is no project to name, and nothing
                // could be written either. Recovery ends the run.
                tracing::warn!(%thread_id, %error, "could not read a run that waits for its folder");
                return;
            }
        };
        let run = { records.runs.iter() }.find(|run| run.id == *run_id);
        let Some(run) = run.filter(|run| run.status == RunStatus::Preparing) else {
            return;
        };
        let Some(Some(strategy)) = run.workspace_preparation.clone() else {
            return;
        };
        if !self.reserve_preparation(command_id) {
            return;
        }
        let thread = &records.thread;
        let in_folder = in_worktree_of(thread, strategy.clone());
        let preparation = || Preparation {
            scheduled: false,
            command_id: command_id.clone(),
            reservation: command_id.clone(),
            project_id: thread.project_id.clone(),
            thread_id: thread_id.clone(),
            run_id: Some(run_id.clone()),
            strategy: in_folder.clone(),
            asked_by: None,
            message: None,
            again: again(&strategy, &in_folder),
            project_check_started_at: None,
        };
        if let Err(error) = self.resume(preparation(), false, false).await {
            self.release_preparation(command_id);
            let why = format!("Workspace preparation failed: {error}");
            self.fail_prepared_run(&preparation(), &why).await;
        }
    }
}

/// A thread that has its worktree already gets no second one.
fn in_worktree_of(thread: &Thread, strategy: WorkspaceStrategy) -> WorkspaceStrategy {
    let path = thread.worktree_path.as_deref();
    let bound = path.zip(thread.branch.as_deref());
    match (strategy, bound) {
        (WorkspaceStrategy::Worktree(asked), Some((path, branch))) => {
            let path = TrimmedNonEmptyString::new(path);
            let branch = GitRefName::new(branch);
            match (path, branch) {
                (Ok(worktree_path), Ok(branch)) => {
                    WorkspaceStrategy::ExistingWorktree(ExistingWorktree {
                        r#type: lit::ExistingWorktree,
                        worktree_path,
                        branch: Some(Some(branch)),
                    })
                }
                _ => WorkspaceStrategy::Worktree(asked),
            }
        }
        (strategy, _) => strategy,
    }
}

/// What is set up again when the worktree that `asked` for is there already.
fn again(asked: &WorkspaceStrategy, in_folder: &WorkspaceStrategy) -> Option<WantedWorktree> {
    let (WorkspaceStrategy::Worktree(asked), WorkspaceStrategy::ExistingWorktree(there)) =
        (asked, in_folder)
    else {
        return None;
    };
    let branch = there.branch.as_ref()?.as_ref()?.to_string();
    Some(WantedWorktree {
        base_ref: asked.base_ref.to_string(),
        branch: Some(branch.clone()),
        reused: Some(MadeWorktree {
            path: there.worktree_path.to_string(),
            branch,
        }),
        ..WantedWorktree::default()
    })
}
