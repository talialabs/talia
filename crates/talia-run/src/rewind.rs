//! The runs a conversation no longer has once its agent rewound it
//! (`runsOffNativeBranch` and `rollBackRewoundRuns`,
//! `ProviderEventIngestor.ts:156-216, 541-617`). Only Pi does that: it can move
//! its conversation back by itself, and then says which of its turns are left.

use std::collections::HashSet;

use talia_contracts::{
    OrchestrationV2CheckpointStatus as CheckpointStatus,
    OrchestrationV2ExecutionNodeStatus as NodeStatus, OrchestrationV2NativeRefStrength as Strength,
};
use talia_model::*;

/// The settled runs of this native conversation whose turns are not among
/// `retained`, without the run that reports it. A run whose turn has no native
/// id counts as gone when it is newer than every run that is left.
pub(crate) fn runs_off_native_branch<'a>(
    runs: &'a [Run],
    attempts: &[RunAttempt],
    turns: &[ProviderTurn],
    provider_thread: &ProviderThreadId,
    retained: &HashSet<&str>,
    reporting: Option<&RunId>,
) -> Vec<&'a Run> {
    let native_turn = |run: &Run| {
        let attempt = run.active_attempt_id.as_ref()?;
        let attempt = attempts.iter().find(|it| it.id == *attempt)?;
        let turn = turns.iter().find(|turn| {
            Some(&turn.id) == attempt.provider_turn_id.as_ref()
                || turn.run_attempt_id.as_ref() == Some(&attempt.id)
        })?;
        let native = turn.native_turn_ref.as_ref()?;
        match native.strength {
            Strength::Strong => native.native_id.as_ref().map(|id| id.as_str()),
            _ => None,
        }
    };
    let settled: Vec<(&Run, Option<&str>)> = runs
        .iter()
        .filter(|run| {
            run.provider_thread_id.as_ref() == Some(provider_thread)
                && Some(&run.id) != reporting
                && matches!(
                    run.status,
                    RunStatus::Completed | RunStatus::Interrupted | RunStatus::Failed
                )
        })
        .map(|run| (run, native_turn(run)))
        .collect();
    let kept = |native: &str| retained.contains(native);
    let last_kept = settled
        .iter()
        .filter(|(_, native)| native.is_some_and(kept))
        .map(|(run, _)| run.ordinal)
        .max();
    settled
        .into_iter()
        .filter(|(run, native)| match native {
            Some(native) => !kept(native),
            None => last_kept.is_none_or(|last| run.ordinal > last),
        })
        .map(|(run, _)| run)
        .collect()
}

/// What marks those runs: their ready checkpoints are stale, and each run and
/// its own node are rolled back.
pub(crate) fn rolled_back(
    records: &ThreadRecords,
    runs: &[&Run],
    reporting_instance: &ProviderInstanceId,
    now: Timestamp,
) -> Vec<EventDraft> {
    let thread = &records.thread.id;
    let draft =
        |run: Option<&RunId>, node: Option<&NodeId>, instance: &ProviderInstanceId, body| {
            let draft = EventDraft::new(thread.clone(), now, body).instance(instance.clone());
            EventDraft {
                run_id: run.cloned(),
                node_id: node.cloned(),
                ..draft
            }
        };
    let gone: HashSet<&RunId> = runs.iter().map(|run| &run.id).collect();
    let mut events: Vec<EventDraft> = records
        .checkpoints
        .iter()
        .filter(|checkpoint| {
            checkpoint.status == CheckpointStatus::Ready
                && checkpoint
                    .run_id
                    .as_ref()
                    .is_some_and(|run| gone.contains(run))
        })
        .map(|checkpoint| {
            let body = EventBody::CheckpointCaptured(Box::new(Checkpoint {
                status: CheckpointStatus::Stale,
                ..checkpoint.clone()
            }));
            let run = checkpoint.run_id.as_ref();
            draft(run, Some(&checkpoint.node_id), reporting_instance, body)
        })
        .collect();
    for run in runs {
        let root = records
            .nodes
            .iter()
            .find(|node| Some(&node.id) == run.root_node_id.as_ref());
        let of_run = |body| {
            let node = root.map(|root| &root.id);
            draft(Some(&run.id), node, &run.provider_instance_id, body)
        };
        events.push(of_run(EventBody::RunUpdated(Box::new(Run {
            status: RunStatus::RolledBack,
            completed_at: Some(now),
            ..(*run).clone()
        }))));
        if let Some(root) = root {
            events.push(of_run(EventBody::NodeUpdated(Box::new(Node {
                status: NodeStatus::RolledBack,
                completed_at: Some(now),
                ..root.clone()
            }))));
        }
    }
    events
}

#[cfg(test)]
mod tests;
