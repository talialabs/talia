//! What happens after the launch has answered (`ThreadLaunchService.ts:689-1565`):
//! make the worktree if one was asked for, record the folder, then release the
//! run. A failure ends the run with the reason.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use serde_json::json;
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_contracts::OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy;
use talia_git::is_temporary_worktree_branch;
use talia_kernel::{Subscription, WantedWorktree, WorkspaceHold, WorktreeAttempt, WorktreeEnd};
use talia_model::*;
use talia_provider::failure::{FailureInput, provider_failure};
use tokio_util::sync::CancellationToken;

use crate::error::{LaunchError, Underlying};
use crate::launch::Launcher;
use crate::strategy;

pub(crate) struct Preparation {
    /// Its commands are named after this one.
    pub command_id: CommandId,
    /// The launch that must not be prepared twice at a time.
    pub reservation: CommandId,
    pub project_id: ProjectId,
    pub thread_id: ThreadId,
    /// Absent for a launch without a message.
    pub run_id: Option<RunId>,
    pub strategy: WorkspaceStrategy,
    /// The thread whose agent asked for the run; [`Launcher::resume`] finds it.
    pub asked_by: Option<ThreadId>,
    /// The run's message, found there too. It names the branch.
    pub message: Option<Message>,
    /// Set when an earlier preparation made the worktree and then failed. The
    /// worktree keeps its branch and is set up again (`reusedWorktree`).
    pub again: Option<WantedWorktree>,
    pub project_check_started_at: Option<Timestamp>,
    /// Whether a scheduled task launched it.
    pub scheduled: bool,
}

/// How far the preparation of a worktree came, for its cleanup.
#[derive(Default)]
struct Reached {
    /// The path the thread is bound to.
    recorded: Option<String>,
    released: bool,
}

impl Preparation {
    fn failed(&self, operation: &'static str) -> impl FnOnce(Underlying) -> LaunchError + use<> {
        let command_id = self.command_id.clone();
        move |cause| LaunchError::Operation {
            command_id,
            operation,
            cause,
        }
    }
}

impl Launcher {
    /// Starts the preparation. It takes over the launch's reservation. Events
    /// after `sequence` can stop the run it is for.
    pub(crate) fn schedule(&self, preparation: Preparation, sequence: i64) {
        // Held before the launch answers, so that a message sent after it waits.
        let worktrees = self.services().worktrees.get().cloned();
        let wanted = match &preparation.strategy {
            WorkspaceStrategy::Worktree(worktree) => {
                let mut wanted = strategy::wanted(worktree);
                wanted.project_check_started_at = preparation.project_check_started_at;
                wanted.uncapped = preparation.scheduled;
                Some(wanted)
            }
            _ => preparation.again.clone(),
        };
        let worktree = wanted.zip(worktrees).map(|(mut wanted, worktrees)| {
            wanted.asked_by = preparation.asked_by.clone();
            let hold = worktrees.hold(&preparation.thread_id);
            (worktrees, wanted, hold)
        });
        let this = self.clone();
        self.tasks().spawn(async move {
            let Preparation {
                thread_id,
                project_id,
                run_id,
                ..
            } = &preparation;
            let Some((worktrees, wanted, hold)) = worktree else {
                if let Err(error) = this.prepare(&preparation).await {
                    this.fail_prepared_run(&preparation, &detail(&error)).await;
                }
                return this.release_preparation(&preparation.reservation);
            };
            let mut hold = Some(hold);
            let attempt = worktrees.begin(thread_id, project_id, wanted);
            let outcome = tokio::select! {
                outcome = this.prepare_worktree(&preparation, attempt.as_ref(), &mut hold) => outcome,
                never = this.cancel_when_over(&preparation, sequence, &attempt) => match never {},
            };
            // Whoever cancelled it learns that it is over.
            drop(attempt);
            // A stop leaves the run as it is, for the recovery that runs after this.
            let stopped = matches!(outcome, Err(LaunchError::Cancelled))
                && this.stopping().is_cancelled();
            if let Err(error) = outcome
                && !stopped
            {
                let detail = detail(&error);
                // No run carries this failure, so the next message must not start
                // in the project's folder.
                if run_id.is_none() && !matches!(error, LaunchError::Cancelled) {
                    worktrees.fail(thread_id, &detail);
                }
                this.fail_prepared_run(&preparation, &detail).await;
            }
            drop(hold);
            this.release_preparation(&preparation.reservation);
        });
    }

    /// Cancels the attempt when its run is stopped or the server stops.
    async fn cancel_when_over(
        &self,
        preparation: &Preparation,
        sequence: i64,
        attempt: &Arc<dyn WorktreeAttempt>,
    ) -> std::convert::Infallible {
        let run_is_over = async {
            let Some(run_id) = &preparation.run_id else {
                return std::future::pending().await;
            };
            let mut events = self.services().sink.get().subscribe(Subscription {
                thread_id: Some(preparation.thread_id.clone()),
                after_sequence: sequence,
                kind: Some("run.updated"),
                ..Subscription::default()
            });
            while let Some(stored) = events.next().await {
                if let Ok(stored) = stored
                    && let EventBody::RunUpdated(run) = &stored.event.body
                    && run.id == *run_id
                    && matches!(run.status, RunStatus::Interrupted | RunStatus::Cancelled)
                {
                    return;
                }
            }
            std::future::pending().await
        };
        tokio::select! {
            () = run_is_over => {}
            () = self.stopping().cancelled() => {}
        }
        attempt.cancel();
        std::future::pending().await
    }

    /// Makes the worktree and starts the turn in it. What fails or is cancelled
    /// on the way is taken back.
    async fn prepare_worktree(
        &self,
        preparation: &Preparation,
        attempt: &dyn WorktreeAttempt,
        hold: &mut Option<WorkspaceHold>,
    ) -> Result<(), LaunchError> {
        let mut reached = Reached::default();
        let steps = self.worktree_steps(preparation, attempt, &mut reached, hold);
        let Err(error) = steps.await else {
            attempt.finish(WorktreeEnd::Done).await;
            return Ok(());
        };
        let cancelled = attempt.is_cancelled();
        let error = if cancelled {
            LaunchError::Cancelled
        } else {
            error
        };
        match cancelled {
            true => attempt.finish(WorktreeEnd::Cancelled).await,
            false => attempt.finish(WorktreeEnd::Failed(&detail(&error))).await,
        }
        // A worktree that was there before is not this attempt's to remove.
        let abandoned = preparation.again.is_none()
            && ((cancelled && !reached.released) || reached.recorded.is_none());
        if abandoned && attempt.discard().await {
            let unbound = self.dispatch(json!({
                "type": "thread.metadata.update",
                "commandId": format!("{}:cancel-workspace", preparation.command_id),
                "threadId": preparation.thread_id,
                "expectedWorktreePath": reached.recorded,
                "worktreePath": null,
                "branch": null,
            }));
            if let Err(error) = unbound.await {
                tracing::debug!(%error, "the thread keeps a worktree that is gone");
            }
        }
        Err(error)
    }

    async fn worktree_steps(
        &self,
        preparation: &Preparation,
        attempt: &dyn WorktreeAttempt,
        reached: &mut Reached,
        hold: &mut Option<WorkspaceHold>,
    ) -> Result<(), LaunchError> {
        let go_on = || match attempt.is_cancelled() {
            true => Err(LaunchError::Cancelled),
            false => Ok(()),
        };
        let there = preparation.again.as_ref();
        let (made, name) = match there.and_then(|again| again.reused.clone()) {
            // The thread shows it already, under the branch it has.
            Some(made) => (made, None),
            None => {
                // The agent waits for this name, so it is asked for before the
                // checkout.
                let asked = strategy::branch(&preparation.strategy);
                let name = match asked.is_none_or(is_temporary_worktree_branch) {
                    true => self.name_branch(preparation, None).await,
                    false => None,
                };
                self.show_progress(preparation, "worktree").await?;
                go_on()?;
                let made = attempt.create().await;
                let made = made.map_err(|cause| {
                    preparation.failed("provision-worktree")(Underlying::Port(cause))
                })?;
                go_on()?;
                self.record_workspace(preparation, Some(&made.branch), Some(&made.path))
                    .await?;
                reached.recorded = Some(made.path.clone());
                (made, name)
            }
        };
        go_on()?;
        let setup = async {
            self.show_progress(preparation, "setup").await?;
            let script = attempt.run_setup_script().await;
            go_on()?;
            script.map_err(|cause| preparation.failed("run-setup-script")(Underlying::Port(cause)))
        };
        let failed = CancellationToken::new();
        let stop = async {
            tokio::select! {
                () = failed.cancelled() => {}
                () = attempt.cancelled() => {}
            }
        };
        // The agent must start on the branch the thread will show.
        let (setup, renamed) = tokio::join!(
            async { setup.await.inspect_err(|_| failed.cancel()) },
            self.rename_branch(preparation, &made.path, &made.branch, name, stop),
        );
        if let Some(renamed) = renamed {
            attempt.branch_renamed(&renamed);
        }
        setup?;
        go_on()?;
        attempt.starting_agent();
        self.release_run(preparation).await?;
        reached.released = true;
        drop(hold.take());
        attempt.agent_started();
        attempt.setup_script_ended().await;
        go_on()
    }

    /// The preparation of a thread in a folder that is there already.
    async fn prepare(&self, preparation: &Preparation) -> Result<(), LaunchError> {
        let folder = self
            .project_folder(&preparation.project_id)
            .await
            .map_err(preparation.failed("resolve-project"))?
            .ok_or_else(|| {
                let gone = Underlying::Text("Project no longer exists.");
                preparation.failed("resolve-project")(gone)
            })?;
        let worktree = match &preparation.strategy {
            WorkspaceStrategy::Root(_) => None,
            WorkspaceStrategy::ExistingWorktree(existing) => Some(existing.worktree_path.as_str()),
            WorkspaceStrategy::Worktree(_) => {
                return Err(LaunchError::Unbuilt(strategy::NO_WORKTREE));
            }
        };
        let branch = match strategy::branch(&preparation.strategy) {
            Some(branch) => Some(branch.to_owned()),
            // A stop leaves the run as it is, for the recovery that runs after this.
            None => tokio::select! {
                biased;
                () = self.stopping().cancelled() => return Ok(()),
                branch = self.current_branch(worktree.unwrap_or(&folder)) => branch,
            },
        };
        // Only a temporary name that the launch gives is replaced. One it finds
        // checked out stays: others may be at work on it.
        let given = strategy::branch(&preparation.strategy);
        let temporary = given.filter(|name| is_temporary_worktree_branch(name));
        let renaming = worktree.zip(temporary);
        let name = match renaming {
            Some((worktree, _)) => self.name_branch(preparation, Some(worktree)).await,
            None => None,
        };
        self.record_workspace(preparation, branch.as_deref(), worktree)
            .await?;
        let failed = CancellationToken::new();
        let rename = async {
            let Some((worktree, branch)) = renaming else {
                return;
            };
            let stop = async {
                tokio::select! {
                    () = failed.cancelled() => {}
                    () = self.stopping().cancelled() => {}
                }
            };
            self.rename_branch(preparation, worktree, branch, name, stop)
                .await;
        };
        let (setup, ()) = tokio::join!(
            async {
                let done = self.set_up(preparation, worktree).await;
                done.inspect_err(|_| failed.cancel())
            },
            rename,
        );
        setup?;
        if renaming.is_some() && self.stopping().is_cancelled() {
            return Ok(());
        }
        self.release_run(preparation).await
    }

    /// Starts the setup script of a worktree that is there already.
    async fn set_up(
        &self,
        preparation: &Preparation,
        worktree: Option<&str>,
    ) -> Result<(), LaunchError> {
        if let Some(worktree) = worktree {
            self.show_progress(preparation, "setup").await?;
            if let Some(worktrees) = self.services().worktrees.get() {
                let Preparation {
                    thread_id,
                    project_id,
                    asked_by,
                    ..
                } = preparation;
                let asked_by = asked_by.clone();
                let script = worktrees.run_setup_script(thread_id, project_id, worktree, asked_by);
                script.await.map_err(|cause| {
                    preparation.failed("run-setup-script")(Underlying::Port(cause))
                })?;
            }
        }
        Ok(())
    }

    async fn show_progress(
        &self,
        preparation: &Preparation,
        phase: &str,
    ) -> Result<(), LaunchError> {
        let Some(run_id) = &preparation.run_id else {
            return Ok(());
        };
        let shown = self.dispatch(json!({
            "type": "prepared-run.progress",
            "commandId": format!("{}:progress:{phase}", preparation.command_id),
            "threadId": preparation.thread_id,
            "runId": run_id,
            "phase": phase,
        }));
        let shown = shown.await.map_err(preparation.failed("update-thread"));
        shown.map(drop)
    }

    async fn record_workspace(
        &self,
        preparation: &Preparation,
        branch: Option<&str>,
        worktree: Option<&str>,
    ) -> Result<(), LaunchError> {
        let recorded = self.dispatch(json!({
            "type": "thread.metadata.update",
            "commandId": format!("{}:workspace", preparation.command_id),
            "threadId": preparation.thread_id,
            "branch": branch,
            "worktreePath": worktree,
        }));
        let recorded = recorded.await.map_err(preparation.failed("update-thread"));
        recorded.map(drop)
    }

    async fn release_run(&self, preparation: &Preparation) -> Result<(), LaunchError> {
        let Some(run_id) = &preparation.run_id else {
            return Ok(());
        };
        let released = self.dispatch(json!({
            "type": "prepared-run.release",
            "commandId": format!("{}:release", preparation.command_id),
            "threadId": preparation.thread_id,
            "runId": run_id,
        }));
        let released = released.await.map_err(preparation.failed("release-run"));
        released.map(drop)
    }

    /// Ends the run with the reason. Nothing else moves it out of "preparing",
    /// where it holds the thread's queue, so a write that fails is tried again.
    pub(crate) async fn fail_prepared_run(&self, preparation: &Preparation, message: &str) {
        let Preparation {
            command_id,
            thread_id,
            run_id,
            ..
        } = preparation;
        let Some(run_id) = run_id else {
            tracing::warn!(%command_id, %thread_id, message, "Thread workspace preparation failed");
            return;
        };
        // `makeProviderFailure`: what the run keeps and every client shows has
        // no credentials in it and is bounded.
        let failure = provider_failure(FailureInput {
            message: Some(message),
            class: Some(FailureClass::ValidationError),
            retryable: Some(false),
            ..FailureInput::default()
        });
        let command = json!({
            "type": "prepared-run.fail",
            "commandId": format!("{command_id}:fail"),
            "threadId": thread_id,
            "runId": run_id,
            "failure": failure,
        });
        let mut delay = Duration::from_secs(1);
        while let Err(error) = self.dispatch(command.clone()).await {
            tracing::warn!(%command_id, %thread_id, %error, message, "Failed to persist thread workspace preparation failure");
            // The read can fail in the same outage, which says nothing about the run.
            let preparing = self
                .records(thread_id, &[RecordField::Runs])
                .await
                .map_or(true, |records| is_preparing(&records, run_id));
            if !preparing {
                return;
            }
            tokio::select! {
                () = self.stopping().cancelled() => return,
                () = tokio::time::sleep(delay) => {}
            }
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }
}

fn is_preparing(records: &ThreadRecords, run_id: &RunId) -> bool {
    records
        .runs
        .iter()
        .any(|run| run.id == *run_id && run.status == RunStatus::Preparing)
}

/// `failureDetail`, with no credentials in it and bounded as a run's failure is:
/// the progress of a new worktree keeps it, and a later message is refused with
/// its words.
fn detail(error: &LaunchError) -> String {
    let text = match error {
        LaunchError::Operation {
            operation, cause, ..
        } => format!(
            "Workspace preparation failed during {}: {cause}",
            operation.replace('-', " ")
        ),
        other => format!("Workspace preparation failed: {other}"),
    };
    let failure = provider_failure(FailureInput {
        message: Some(&text),
        ..FailureInput::default()
    });
    failure.message.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_of_a_failure_has_no_credentials_and_is_bounded() {
        let text = format!(
            "fetch https://me:hunter2@example.com/a.git refused {}",
            "a".repeat(5000)
        );
        let error = LaunchError::Operation {
            command_id: CommandId::new("command:web").expect("an id"),
            operation: "create-worktree",
            cause: Underlying::Port(talia_kernel::cause(text)),
        };
        let kept = detail(&error);
        assert!(kept.starts_with(
            "Workspace preparation failed during create worktree: \
             fetch https://example.com/a.git refused"
        ));
        assert_eq!(kept.encode_utf16().count(), 4096);
    }
}
