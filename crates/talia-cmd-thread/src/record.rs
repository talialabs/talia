//! `thread.created.record`: the card in the parent's timeline saying a thread
//! was made (`Orchestrator.ts:12856-12959`).

use talia_contracts::{
    NonNegativeInt, OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2TurnItemThreadCreated as ThreadCreatedItem,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, cause};
use talia_model::{Command, EventBody, EventDraft, RecordField, TurnItem, derive};
use talia_rules::provider_turn_for_run;

use crate::helpers::refuse;

pub(crate) async fn record(
    cx: &mut Decide<'_>,
    command: &Command,
    record: &talia_contracts::OrchestrationV2CommandThreadCreatedRecord,
) -> Result<(), DispatchError> {
    let parent_id = &record.parent_thread_id;
    let parent = cx
        .records(
            parent_id,
            &[
                RecordField::Runs,
                RecordField::Nodes,
                RecordField::ProviderTurns,
                RecordField::Attempts,
            ],
            RecordFilter::default(),
        )
        .await?;
    let target = cx
        .records(
            &record.target_thread_id,
            &[RecordField::Runs],
            RecordFilter {
                run_ids: Some(record.target_run_id.iter().cloned().collect()),
                ..RecordFilter::default()
            },
        )
        .await?;
    let run = parent
        .runs
        .iter()
        .find(|run| run.id == record.parent_run_id);
    let node = parent
        .nodes
        .iter()
        .find(|node| node.id == record.parent_node_id);
    let Some(run) = run.filter(|run| {
        node.is_some_and(|node| node.run_id.as_ref() == Some(&record.parent_run_id))
            && run.root_node_id.as_ref() == Some(&record.parent_node_id)
    }) else {
        return Err(refuse(
            cx,
            command,
            format!(
                "Parent node {} is not the root of run {}.",
                record.parent_node_id, record.parent_run_id
            ),
        ));
    };
    if parent.thread.project_id != target.thread.project_id {
        return Err(refuse(
            cx,
            command,
            format!(
                "Target thread {} belongs to another project.",
                record.target_thread_id
            ),
        ));
    }
    if let Some(target_run) = &record.target_run_id
        && !target.runs.iter().any(|run| run.id == *target_run)
    {
        return Err(refuse(
            cx,
            command,
            format!(
                "Target run {target_run} does not belong to thread {}.",
                record.target_thread_id
            ),
        ));
    }

    let now = cx.now();
    let stored = cx
        .reads
        .next_turn_item_ordinal(parent_id)
        .await
        .map_err(|error| DispatchError::Projection {
            thread_id: parent_id.clone(),
            cause: Some(cause(error)),
        })?;
    // Items planned by this command are not stored yet.
    let planned = cx.plan.events.iter().filter_map(|event| match &event.body {
        EventBody::TurnItemUpdated(item) if event.thread_id == *parent_id => {
            talia_contracts::stored::to_value(item.as_ref())
                .ok()
                .and_then(|item| item["ordinal"].as_u64())
                .map(|ordinal| ordinal + 1)
        }
        _ => None,
    });
    let ordinal = planned.fold(stored, u64::max);
    let selection = &target.thread.model_selection;
    let item = TurnItem::ThreadCreated(Box::new(ThreadCreatedItem {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::created_thread_turn_item(&record.command_id),
        thread_id: parent_id.clone(),
        run_id: Some(record.parent_run_id.clone()),
        node_id: Some(record.parent_node_id.clone()),
        provider_thread_id: run.provider_thread_id.clone(),
        provider_turn_id: provider_turn_for_run(&parent, run).map(|turn| turn.id.clone()),
        native_item_ref: None,
        parent_item_id: None,
        ordinal: NonNegativeInt::from(ordinal),
        status: ItemStatus::Completed,
        title: Some(target.thread.title.to_string()),
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        r#type: Default::default(),
        target_thread_id: record.target_thread_id.clone(),
        target_run_id: record.target_run_id.clone(),
        target_provider_instance_id: selection.instance_id.clone(),
        target_model: selection.model.clone(),
    }));
    cx.emit(
        EventDraft::new(
            parent_id.clone(),
            now,
            EventBody::TurnItemUpdated(Box::new(item)),
        )
        .run(record.parent_run_id.clone())
        .node(record.parent_node_id.clone())
        .instance(run.provider_instance_id.clone()),
    );
    Ok(())
}
