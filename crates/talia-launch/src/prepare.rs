//! What happens after the launch has answered (`ThreadLaunchService.ts:689-1491`):
//! record the folder's branch, then release the run. A failure ends the run
//! with the reason.

use std::time::Duration;

use serde_json::json;
use talia_model::*;

use crate::error::{LaunchError, Underlying};
use crate::launch::{Launcher, NO_WORKTREE, Strategy};

/// `MAX_PROVIDER_FAILURE_MESSAGE_LENGTH`
const MESSAGE_LIMIT: usize = 4096;

pub(crate) struct Preparation {
    pub command_id: CommandId,
    pub project_id: ProjectId,
    pub thread_id: ThreadId,
    /// Absent for a launch without a message.
    pub run_id: Option<RunId>,
    pub strategy: Strategy,
}

impl Launcher {
    /// Starts the preparation, unless an earlier attempt has already ended the
    /// run's. The caller holds the launch's reservation, which this takes over
    /// when it succeeds.
    pub(crate) async fn schedule(&self, preparation: Preparation) -> Result<(), Underlying> {
        if let Some(run_id) = &preparation.run_id {
            let records = self
                .records(&preparation.thread_id, &[RecordField::Runs])
                .await?;
            if !is_preparing(&records, run_id) {
                self.release_preparation(&preparation.command_id);
                return Ok(());
            }
        }
        let this = self.clone();
        self.tasks().spawn(async move {
            if let Err(error) = this.prepare(&preparation).await {
                this.fail_prepared_run(&preparation, &detail(&error)).await;
            }
            this.release_preparation(&preparation.command_id);
        });
        Ok(())
    }

    async fn prepare(&self, preparation: &Preparation) -> Result<(), LaunchError> {
        let Preparation {
            command_id,
            project_id,
            thread_id,
            run_id,
            strategy,
        } = preparation;
        let failed = |operation: &'static str| {
            move |cause: Underlying| LaunchError::Operation {
                command_id: command_id.clone(),
                operation,
                cause,
            }
        };
        let folder = self
            .project_folder(project_id)
            .await
            .map_err(failed("resolve-project"))?
            .ok_or_else(|| {
                failed("resolve-project")(Underlying::Text("Project no longer exists."))
            })?;
        let Strategy::Root { branch } = strategy else {
            return Err(LaunchError::Unbuilt(NO_WORKTREE));
        };
        // A stop leaves the run as it is, for the recovery that runs after this.
        let branch = tokio::select! {
            biased;
            () = self.stopping().cancelled() => return Ok(()),
            branch = self.launch_branch(branch.as_deref(), &folder) => branch,
        };
        self.dispatch(json!({
            "type": "thread.metadata.update",
            "commandId": format!("{command_id}:workspace"),
            "threadId": thread_id,
            "branch": branch,
            "worktreePath": null,
        }))
        .await
        .map_err(failed("update-thread"))?;
        if let Some(run_id) = run_id {
            self.dispatch(json!({
                "type": "prepared-run.release",
                "commandId": format!("{command_id}:release"),
                "threadId": thread_id,
                "runId": run_id,
            }))
            .await
            .map_err(failed("release-run"))?;
        }
        Ok(())
    }

    /// Ends the run with the reason. Nothing else moves it out of "preparing",
    /// where it holds the thread's queue, so a write that fails is tried again.
    async fn fail_prepared_run(&self, preparation: &Preparation, message: &str) {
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
        .any(|run| run.id == *run_id && json!(run.status) == "preparing")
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
