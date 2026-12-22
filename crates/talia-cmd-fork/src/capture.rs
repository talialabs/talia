//! The latest stable turn is the one with a checkpoint, so a fork or a merge
//! back right after a turn waits until that is taken (`awaitLatestRunCapture`,
//! `Orchestrator.ts:4142-4176`). Outside the locks, which taking it needs.

use talia_contracts::OrchestrationV2ThreadForkSourcePoint as SourcePoint;
use talia_kernel::{Reads, RecordFilter};
use talia_model::{ClientCommand, Command, RecordField, RunStatus};
use talia_rules as rules;

use crate::Services;

/// What cannot be read is left to the decision.
pub(crate) async fn awaited(services: &Services, reads: &dyn Reads, command: &Command) {
    let Command::Client(command) = command else {
        return;
    };
    let source = match command.as_ref() {
        ClientCommand::ThreadFork(fork) => (&fork.source_thread_id, &fork.source_point),
        ClientCommand::ThreadMergeBack(merge) => (&merge.source_thread_id, &merge.source_point),
        _ => return,
    };
    let (thread_id, SourcePoint::LatestStable(_)) = source else {
        return;
    };
    let Some(outbox) = services.outbox.get() else {
        return;
    };
    let runs = reads.thread_records(thread_id, &[RecordField::Runs], RecordFilter::default());
    let Ok(records) = runs.await else {
        return;
    };
    let Some(latest) = rules::latest_started_run(&records.runs) else {
        return;
    };
    if latest.status != RunStatus::Completed || latest.checkpoint_id.is_some() {
        return;
    }
    let capture = format!("effect:checkpoint.capture:{}", latest.id);
    if let Ok(true) = reads.effect_is_unsettled(&capture).await {
        // It is over in any case, and the decision looks at what came of it.
        let _ = outbox.wait_settled(&capture).await;
    }
}
