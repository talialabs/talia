//! What happens after the launch has answered (`ThreadLaunchService.ts:689-1565`):
//! make the worktree if one was asked for, record the folder, then release the
//! run. A failure ends the run with the reason.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use serde_json::json;
use talia_contracts::OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy;
use talia_git::is_temporary_worktree_branch;
use talia_kernel::{Subscription, WorkspaceHold, WorktreeAttempt, WorktreeEnd};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::error::{LaunchError, Underlying};
use crate::launch::Launcher;
use crate::strategy;

/// `MAX_PROVIDER_FAILURE_MESSAGE_LENGTH`
const MESSAGE_LIMIT: usize = 4096;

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
    /// Whether an earlier preparation made the worktree, which keeps its branch.
    pub is_reused: bool,
    pub project_check_started_at: Option<Timestamp>,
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
        let worktree = match (&preparation.strategy, worktrees) {
            (WorkspaceStrategy::Worktree(worktree), Some(worktrees)) => {
                let mut wanted = strategy::wanted(worktree);
                wanted.project_check_started_at = preparation.project_check_started_at;
                wanted.asked_by = preparation.asked_by.clone();
                let message = preparation.message.as_ref();
                wanted.uncapped = message
                    .and_then(|message| message.scheduled_task_id.as_ref())
                    .is_some_and(Option::is_some);
                let hold = worktrees.hold(&preparation.thread_id);
                Some((worktrees, wanted, hold))
            }
            _ => None,
        };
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
        let abandoned = (cancelled && !reached.released) || reached.recorded.is_none();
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
        // The agent waits for this name, so it is asked for before the checkout.
        let asked = strategy::branch(&preparation.strategy);
        let name = match asked.is_none_or(is_temporary_worktree_branch) {
            true => self.name_branch(preparation, None).await,
            false => None,
        };
        self.show_progress(preparation, "worktree").await?;
        go_on()?;
        let made = attempt.create().await;
        let made = made
            .map_err(|cause| preparation.failed("provision-worktree")(Underlying::Port(cause)))?;
        go_on()?;
        self.record_workspace(preparation, Some(&made.branch), Some(&made.path))
            .await?;
        reached.recorded = Some(made.path.clone());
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
        let temporary = { branch.as_deref() }.filter(|name| is_temporary_worktree_branch(name));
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
        let command = json!({
            "type": "prepared-run.fail",
            "commandId": format!("{command_id}:fail"),
            "threadId": thread_id,
            "runId": run_id,
            "failure": {
                "class": "validation_error",
                "message": message,
                "code": null,
                "retryable": false,
            },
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

/// `failureDetail`, as `makeProviderFailure` bounds it. Upstream also redacts
/// secrets; nothing here quotes a command or a URL.
fn detail(error: &LaunchError) -> String {
    let detail = match error {
        LaunchError::Operation {
            operation, cause, ..
        } => format!(
            "Workspace preparation failed during {}: {cause}",
            operation.replace('-', " ")
        ),
        other => format!("Workspace preparation failed: {other}"),
    };
    bounded(&detail)
}

fn bounded(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '\t' | '\n' | '\r' => c,
            c if c.is_ascii_control() => ' ',
            c => c,
        })
        .collect();
    let clean = clean.trim();
    // Lengths are JavaScript's, in UTF-16 units.
    if clean.encode_utf16().count() <= MESSAGE_LIMIT {
        return clean.to_owned();
    }
    let mut length = 0;
    let mut kept: String = clean
        .chars()
        .take_while(|c| {
            length += c.len_utf16();
            length < MESSAGE_LIMIT
        })
        .collect();
    kept.push('…');
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_is_cut_to_the_limit() {
        let cut = bounded(&"a".repeat(5000));
        assert_eq!(cut.encode_utf16().count(), MESSAGE_LIMIT);
        assert!(cut.ends_with('…'));
        assert_eq!(bounded(" a\u{1}b "), "a b");
    }
}
