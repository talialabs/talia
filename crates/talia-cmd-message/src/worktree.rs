//! A message to a thread that was launched into a new worktree without one
//! (`awaitLaunchWorktree` and `ensureLaunchWorktree`, `Orchestrator.ts:4197-4228`).

use talia_contracts::{
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
};
use talia_kernel::{DispatchError, Place, ReadError, Reads, RecordFilter, WorkspaceHolds};
use talia_model::*;
use talia_rules as rules;

use crate::refuse::projection;

/// Waits for the worktree, and refuses the message when it could not be made:
/// the run would start in the project's own checkout. Outside the thread's lock,
/// which recording the worktree needs.
pub(crate) async fn ensure(
    holds: &dyn WorkspaceHolds,
    reads: &dyn Reads,
    command: &Command,
    message: &MessageCommand,
    place: &mut Place,
) -> Result<(), DispatchError> {
    if !matches!(
        message.dispatch_mode,
        DispatchMode::StartImmediately(_) | DispatchMode::QueueAfterActive(_)
    ) {
        return Ok(());
    }
    let thread_id = &message.thread_id;
    if holds.is_held(thread_id) && waits(reads, thread_id).await {
        place.leave();
        holds.released(thread_id).await;
    }
    let Some(failure) = holds.failure(thread_id) else {
        return Ok(());
    };
    let thread = reads.find_thread(thread_id).await;
    let thread = thread
        .and_then(|found| found.ok_or_else(|| ReadError::NotFound(thread_id.clone())))
        .map_err(|error| projection(thread_id, error))?;
    if thread.worktree_path.is_some() {
        return Ok(());
    }
    Err(DispatchError::rejected(
        command,
        format!(
            "This thread's worktree could not be created, so it will not run in the project's own checkout. Launch a new thread to try again. {failure}"
        ),
    ))
}

/// Behind an active run the message queues instead. What cannot be read is left
/// to the decision.
async fn waits(reads: &dyn Reads, thread_id: &ThreadId) -> bool {
    let records = reads
        .thread_records(thread_id, &[RecordField::Runs], RecordFilter::default())
        .await;
    records.is_ok_and(|records| {
        records.thread.worktree_path.is_none() && !records.runs.iter().any(rules::is_active_run)
    })
}
