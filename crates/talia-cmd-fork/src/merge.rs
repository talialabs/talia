//! `thread.merge_back`: what a fork did goes along with the next message of the
//! thread it came from (`Orchestrator.ts:7405-7570`). This only stores a
//! transfer that waits for that message.

use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CommandThreadMergeBack as MergeBack,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_prims::ids;
use talia_rules as rules;

use crate::fork::point_kind;
use crate::helpers::{projection, refuse, refuse_above_limit, value};

const SOURCE: [RecordField; 6] = [
    RecordField::Runs,
    RecordField::Checkpoints,
    RecordField::ProviderThreads,
    RecordField::ProviderTurns,
    RecordField::Attempts,
    RecordField::ContextTransfers,
];
const TARGET: [RecordField; 2] = [RecordField::Runs, RecordField::ContextTransfers];

pub(crate) async fn merge_back(
    cx: &mut Decide<'_>,
    command: &Command,
    merge: &MergeBack,
) -> Result<(), DispatchError> {
    let (source_id, target_id) = (&merge.source_thread_id, &merge.target_thread_id);
    let source = { cx.reads }
        .thread_records(source_id, &SOURCE, RecordFilter::default())
        .await;
    let source = source.map_err(|error| projection(source_id, error))?;
    refuse_above_limit(cx, command, &source.thread)?;
    let target = { cx.reads }
        .thread_records(target_id, &TARGET, RecordFilter::default())
        .await;
    let target = target.map_err(|error| projection(target_id, error))?;

    if let Some(why) = refusal(&source, &target) {
        return Err(refuse(cx, command, why));
    }
    let point = &merge.source_point;
    let Some(run) = rules::run_for_source_point(&source.runs, &source.checkpoints, point) else {
        let why = format!(
            "No stable source run was found for merge-back source {}.",
            point_kind(point)
        );
        return Err(refuse(cx, command, why));
    };
    if !matches!(run.status, RunStatus::Completed | RunStatus::Waiting) {
        let why = format!(
            "Merge-back source run {} is {}; only provider-finished runs are supported.",
            run.id,
            run.status.as_str()
        );
        return Err(refuse(cx, command, why));
    }
    let forked = source.context_transfers.iter().rfind(|transfer| {
        transfer.r#type == TransferType::Fork
            && transfer.source_thread_id == *target_id
            && transfer.target_thread_id == *source_id
    });
    let Some(forked) = forked else {
        let why = format!("No fork transfer exists between {target_id} and {source_id}.");
        return Err(refuse(cx, command, why));
    };

    let now = value(&merge.created_at).copied();
    let now = now.unwrap_or_else(|| cx.now());
    let id = ids::context_transfer(
        "merge_back",
        source_id.as_str(),
        target_id.as_str(),
        &cx.env.uuids.v4(),
    );
    let provider_thread = rules::provider_thread_for_run(&source.provider_threads, run);
    let transfer = ContextTransfer {
        id: ContextTransferId::new(id.clone()).expect("the id has a prefix"),
        r#type: TransferType::MergeBack,
        source_thread_id: source_id.clone(),
        target_thread_id: target_id.clone(),
        source_point: rules::context_source_point_for_run(&source, run),
        base_point: Some(forked.source_point.clone()),
        source_provider_instance_id: Some(run.provider_instance_id.clone()),
        source_token_usage: None,
        target_provider_instance_id: Some(target.thread.model_selection.instance_id.clone()),
        target_run_id: None,
        status: TransferStatus::Pending,
        resolution: None,
        created_by: merge.created_by,
        error: { provider_thread.is_none() }
            .then(|| "Source merge-back run has no provider thread.".to_owned()),
        created_at: now,
        updated_at: now,
        consumed_at: None,
    };

    let emit = |cx: &mut Decide<'_>, body| {
        let draft = EventDraft::new(target_id.clone(), now, body);
        cx.emit(draft.instance(run.provider_instance_id.clone()));
    };
    // The new one tells everything since the fork, so the earlier one is not needed.
    let earlier = { target.context_transfers.iter() }.filter(|transfer| {
        waits_for(transfer, target_id) && transfer.source_thread_id == *source_id
    });
    for pending in earlier {
        let mut superseded = pending.clone();
        superseded.status = TransferStatus::Superseded;
        superseded.error = Some(format!("Superseded by merge-back transfer {id}."));
        superseded.updated_at = now;
        let body = EventBody::ContextTransferUpdated(Box::new(superseded));
        emit(cx, body);
    }
    let body = EventBody::ContextTransferCreated(Box::new(transfer));
    emit(cx, body);
    Ok(())
}

/// Merged back into this thread, which has had no message since.
fn waits_for(transfer: &ContextTransfer, target: &ThreadId) -> bool {
    transfer.r#type == TransferType::MergeBack
        && transfer.status == TransferStatus::Pending
        && transfer.target_thread_id == *target
}

/// Why nothing goes from one of these threads to the other, whatever the turn.
fn refusal(source: &ThreadRecords, target: &ThreadRecords) -> Option<String> {
    let (source_id, target_id) = (&source.thread.id, &target.thread.id);
    let lineage = &source.thread.lineage;
    if lineage.relationship_to_parent != Some(Relationship::Fork)
        || lineage.parent_thread_id.as_ref() != Some(target_id)
    {
        return Some(format!("Thread {source_id} is not a fork of {target_id}."));
    }
    if source.thread.deleted_at.is_some() {
        return Some(format!("Thread {source_id} was deleted."));
    }
    if target.thread.deleted_at.is_some() || target.thread.archived_at.is_some() {
        return Some(format!("Thread {target_id} is archived or deleted."));
    }
    let busy = |run: &Run| rules::is_active_run(run) || run.status == RunStatus::Queued;
    if target.runs.iter().any(busy) {
        return Some(
            "Finish or stop the target thread's active work and clear its queue before merging \
             back."
                .to_owned(),
        );
    }
    let mut waiting =
        { target.context_transfers.iter() }.filter(|transfer| waits_for(transfer, target_id));
    waiting
        .any(|transfer| transfer.source_thread_id != *source_id)
        .then(|| {
            format!(
                "Thread {target_id} already has pending context from another side chat or fork. \
                 Send a message there first."
            )
        })
}
