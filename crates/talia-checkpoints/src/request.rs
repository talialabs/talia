//! The commands `checkpoint.rollback` and `checkpoint.rollback.fail`
//! (`Orchestrator.ts:17093-17395`). The first only checks and records the
//! request; the effect [`crate::RollbackEffect`] does the work.

use async_trait::async_trait;
use talia_contracts::{
    OrchestrationV2AppThreadRollbackFailure as Failure, OrchestrationV2CheckpointStatus as Status,
    OrchestrationV2CommandCheckpointRollback as Rollback, TrimmedNonEmptyString,
};
use talia_kernel::{
    CommandHandler, Decide, DispatchError, EffectRequest, Reads, RecordFilter, ThreadTaskFolder,
    cause,
};
use talia_model::*;
use talia_rules::{CapabilityCheck, provider_turn_for_run};

use crate::isolation::Isolation;
use crate::rewind::{Rewind, Target, is_baseline_between_runs, is_inline, ordinal_of};
use crate::rollback::RollbackServices;
use crate::undo;

pub(crate) const SHARED_WORKSPACE: &str = "File restore requires an isolated worktree. This workspace may contain changes from another thread or a side chat. Rewind the conversation without restoring files instead, or delete side chats you no longer need.";

/// Decides both commands.
pub struct RollbackCommands {
    services: RollbackServices,
}

impl RollbackCommands {
    pub fn new(services: RollbackServices) -> Self {
        Self { services }
    }

    async fn request(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
        asked: &Rollback,
    ) -> Result<(), DispatchError> {
        let fields = [
            RecordField::ProviderThreads,
            RecordField::Checkpoints,
            RecordField::CheckpointScopes,
            RecordField::Runs,
            RecordField::ProviderTurns,
            RecordField::Attempts,
        ];
        let records = cx.records(&asked.thread_id, &fields, RecordFilter::default());
        let records = records.await?;
        let thread = &records.thread;
        let fail = |why: String| cx.fail(command, cause(why));
        if thread.deleted_at.is_some() {
            return Err(fail(format!("Thread {} is deleted.", thread.id)));
        }
        if thread.archived_at.is_some() {
            return Err(fail(format!("Thread {} is archived.", thread.id)));
        }
        let provider_thread = { records.provider_threads.iter() }
            .find(|it| Some(&it.id) == thread.active_provider_thread_id.as_ref())
            .ok_or_else(|| fail("No active provider thread exists for rollback.".to_owned()))?;
        if provider_thread.provider_session_id.is_none() {
            let id = &provider_thread.id;
            return Err(fail(format!(
                "Provider thread {id} has no provider session."
            )));
        }
        self.ensure_agent_can(cx, command, thread).await?;

        let id = &asked.checkpoint_id;
        let checkpoint = { records.checkpoints.iter() }
            .find(|it| it.id == *id)
            .ok_or_else(|| fail(format!("Checkpoint {id} was not found.")))?;
        let restores = asked.restore_files != Some(Some(false));
        let between_runs = is_baseline_between_runs(checkpoint);
        if between_runs {
            if restores {
                let why = "The preceding run has no file checkpoint. Rewind the conversation and keep file changes.";
                return Err(fail(why.to_owned()));
            }
            let target = Target {
                provider_thread: &provider_thread.id,
                checkpoint: id,
                scope: &asked.scope_id,
            };
            let rewind = Rewind::read(cx.reads.as_ref(), &thread.id, &target);
            let rewind = { rewind.await }.map_err(|error| cx.fail(command, cause(error)))?;
            if !rewind.first_handoff.as_ref().is_some_and(is_inline) {
                let why =
                    "The provider conversation cannot be restored to the start of this handoff.";
                return Err(fail(why.to_owned()));
            }
        }
        let ordinal = ordinal_of(checkpoint);
        let task = if restores {
            let found = undo::task_folder(&self.services.repositories, thread).await;
            found.map_err(|error| cx.fail(command, error))?
        } else {
            None
        };
        let repositories = undo::restores_repositories(task.as_ref(), &records, ordinal);
        if !can_go_back_to(checkpoint, restores, repositories) {
            let status = checkpoint.status.as_str();
            return Err(fail(format!(
                "Checkpoint {id} is {status} and cannot be restored."
            )));
        }
        let scope_id = &checkpoint.scope_id;
        let scope = { records.checkpoint_scopes.iter() }
            .find(|it| it.id == *scope_id)
            .ok_or_else(|| fail(format!("Checkpoint scope {scope_id} was not found.")))?;
        if scope.id != asked.scope_id {
            return Err(fail(format!(
                "Checkpoint {id} belongs to scope {scope_id}, not {}.",
                asked.scope_id
            )));
        }
        // They follow the checkpoints of the thread.
        if scope.repository_path.is_some() {
            return Err(fail(format!(
                "Checkpoint {id} belongs to a tracked repository; roll back to the thread's own checkpoint instead."
            )));
        }
        if restores {
            let isolation = self.isolation(cx.reads);
            let holds = isolation.holds(thread, scope, task.as_ref()).await;
            if !holds.map_err(|error| cx.fail(command, error))? {
                return Err(fail(SHARED_WORKSPACE.to_owned()));
            }
        }
        if !between_runs && ordinal > 0 {
            let run = records.runs.iter().find(|run| run.ordinal == ordinal);
            let run = run.filter(|run| run.status != RunStatus::RolledBack);
            let turn = run.and_then(|run| provider_turn_for_run(&records, run));
            let turn = turn.ok_or_else(|| {
                fail(format!(
                    "Cannot roll back to checkpoint {id}: its provider turn is unavailable."
                ))
            })?;
            if turn.provider_thread_id != provider_thread.id {
                return Err(fail(format!(
                    "Cannot roll back provider thread {} to checkpoint {id}: target provider turn {} belongs to provider thread {}.",
                    provider_thread.id, turn.id, turn.provider_thread_id
                )));
            }
        }

        let now = cx.now();
        let updated = Thread {
            rollback_request_id: Some(Some(asked.command_id.clone())),
            rollback_failure: Some(None),
            rollback_unrestored: Some(None),
            updated_at: now,
            ..thread.clone()
        };
        let updated = EventBody::ThreadMetadataUpdated(Box::new(updated));
        let updated = EventDraft::new(thread.id.clone(), now, updated);
        cx.emit(updated.instance(thread.provider_instance_id.clone()));
        let request = EventBody::CheckpointRollbackRequested(Box::new(RollbackRequest {
            scope_id: scope.id.clone(),
            checkpoint_id: id.clone(),
            requested_at: now,
        }));
        let request = EventDraft::new(thread.id.clone(), now, request);
        cx.emit(request.instance(thread.model_selection.instance_id.clone()));
        cx.effect(
            command,
            &format!("provider-thread.rollback:{}:{id}", provider_thread.id),
            EffectRequest::ThreadRollback {
                restore_files: asked.restore_files.flatten(),
                provider_thread_id: provider_thread.id.clone(),
                checkpoint_id: id.clone(),
                scope_id: scope.id.clone(),
            },
        );
        Ok(())
    }

    fn isolation(&self, reads: &std::sync::Arc<dyn Reads>) -> Isolation {
        Isolation {
            reads: reads.clone(),
            shells: self.services.shells.clone(),
            projects: self.services.projects.clone(),
            imported: self.services.imported.clone(),
        }
    }

    /// The agent the next message goes to can take turns back.
    async fn ensure_agent_can(
        &self,
        cx: &Decide<'_>,
        command: &Command,
        thread: &Thread,
    ) -> Result<(), DispatchError> {
        let instance = &thread.model_selection.instance_id;
        let failed = |error| DispatchError::Adapter {
            command_id: command.command_id().clone(),
            provider_instance_id: instance.clone(),
            cause: Some(error),
        };
        let adapter = { self.services.adapter(instance).await }.map_err(|e| failed(cause(e)))?;
        let capabilities = { adapter.capabilities().await }.map_err(|e| failed(cause(e)))?;
        let check = CapabilityCheck {
            command_id: command.command_id(),
            thread_id: &thread.id,
            provider_instance_id: instance,
            capabilities: &capabilities,
        };
        { check.ensure_rollback() }.map_err(|error| cx.fail(command, cause(error)))
    }

    /// The rollback was given up: the client shows why.
    async fn give_up(
        cx: &mut Decide<'_>,
        command: &Command,
        thread_id: &ThreadId,
        request_id: &CommandId,
        message: &TrimmedNonEmptyString,
    ) -> Result<(), DispatchError> {
        let found = cx.reads.find_thread(thread_id).await;
        let found = found.and_then(|thread| {
            thread.ok_or_else(|| talia_kernel::ReadError::NotFound(thread_id.clone()))
        });
        let thread = found.map_err(|error| cx.fail(command, cause(error)))?;
        if thread.deleted_at.is_some() {
            return Ok(());
        }
        if { thread.rollback_request_id.iter().flatten() }.next() != Some(request_id) {
            let why = format!("Rollback {request_id} is no longer the thread's current rollback.");
            return Err(cx.fail(command, cause(why)));
        }
        let now = cx.now();
        let instance = thread.provider_instance_id.clone();
        let updated = Thread {
            rollback_failure: Some(Some(Failure {
                request_id: request_id.clone(),
                message: message.clone(),
            })),
            updated_at: now,
            ..thread
        };
        let updated = EventBody::ThreadMetadataUpdated(Box::new(updated));
        cx.emit(EventDraft::new(thread_id.clone(), now, updated).instance(instance));
        Ok(())
    }
}

/// The project's folder is no repository, so that it has no snapshots.
pub(crate) fn is_linked(task: &ThreadTaskFolder) -> bool {
    !task.project_is_worktree
}

/// Without a snapshot only the conversation can go back, and the repositories
/// that have snapshots of their own.
pub(crate) fn can_go_back_to(checkpoint: &Checkpoint, restores: bool, repositories: bool) -> bool {
    match checkpoint.status {
        Status::Ready => true,
        Status::Missing => !restores || repositories,
        Status::Error => !restores,
        Status::Stale => false,
    }
}

#[async_trait]
impl CommandHandler for RollbackCommands {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        match command {
            Command::Client(client) => {
                if let ClientCommand::CheckpointRollback(asked) = client.as_ref() {
                    return self.request(cx, command, asked).await;
                }
            }
            Command::Internal(internal) => {
                if let InternalCommand::CheckpointRollbackFail {
                    thread_id,
                    request_id,
                    message,
                    ..
                } = internal.as_ref()
                {
                    return Self::give_up(cx, command, thread_id, request_id, message).await;
                }
            }
            _ => {}
        }
        Err(cx.fail(command, cause("not a rollback")))
    }
}
