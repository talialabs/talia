//! `thread.delete`: the thread, its side chats and the subagents working for
//! it (`Orchestrator.ts:2286-2327` and `18793-18870`, `ThreadDeletion.ts`).

use talia_contracts::{
    CommandId, OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderSessionStatus as SessionStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2RuntimeRequestResponseCapabilityNotResumable as NotResumable,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
};
use talia_kernel::{CancelEffects, Decide, DispatchError, EffectRequest, RecordFilter, cause};
use talia_model::{
    ClientCommand, Command, EventBody, EventDraft, ProviderSessionDetached, RecordField, Run,
    RunStatus, ThreadId, ThreadRecords, Timestamp, TurnItem,
};

use crate::archive;
use crate::helpers::value;

const CANCELLED_EFFECTS: [&str; 5] = [
    "provider-runtime.continue",
    "thread-title.generate",
    "provider-turn.start",
    "provider-turn.restart",
    "provider-thread.rollback",
];

pub(crate) async fn delete(
    cx: &mut Decide<'_>,
    command: &Command,
    delete: &talia_contracts::OrchestrationV2CommandThreadDelete,
) -> Result<(), DispatchError> {
    // Checked under the thread lock: a message sent since the client looked
    // keeps the thread.
    if value(&delete.only_if_unused) == Some(&true) {
        let used = cx
            .records(
                &delete.thread_id,
                &[RecordField::Runs, RecordField::Messages],
                RecordFilter::default(),
            )
            .await?;
        if !used.runs.is_empty() || !used.messages.is_empty() {
            return Ok(());
        }
    }
    let cascade = cascade(cx, &delete.thread_id).await?;
    let now = cx.now();
    thread(cx, command, now).await?;
    for child in &cascade {
        let id = CommandId::new(format!("{}:cascade:{child}", delete.command_id))
            .map_err(|error| cx.fail(command, cause(error.to_string())))?;
        let mut nested = delete.clone();
        nested.command_id = id;
        nested.thread_id = child.clone();
        let nested = Command::from(ClientCommand::ThreadDelete(nested));
        thread(cx, &nested, now).await?;
    }
    let mut thread_ids = vec![delete.thread_id.clone()];
    thread_ids.extend(cascade);
    cx.plan.cancel_effects = Some(CancelEffects {
        thread_ids,
        kinds: CANCELLED_EFFECTS.to_vec(),
        reason: "Thread deleted.".to_owned(),
    });
    Ok(())
}

/// Side chats first, then what is nested below, parents before children.
async fn cascade(cx: &Decide<'_>, root: &ThreadId) -> Result<Vec<ThreadId>, DispatchError> {
    let mut queue = vec![root.clone()];
    queue.extend(archive::side_chats(cx, root).await?);
    let nested =
        cx.reads
            .live_nested_threads(root)
            .await
            .map_err(|error| DispatchError::Projection {
                thread_id: root.clone(),
                cause: Some(cause(error)),
            })?;
    let mut index = 0;
    while index < queue.len() {
        for (child, parent) in &nested {
            if *parent == queue[index] && !queue.contains(child) {
                queue.push(child.clone());
            }
        }
        index += 1;
    }
    queue.remove(0);
    Ok(queue)
}

/// Ends everything of one thread (`planThreadDeletion`).
async fn thread(
    cx: &mut Decide<'_>,
    command: &Command,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let id = command.thread_id().clone();
    let records = cx
        .records(
            &id,
            &[
                RecordField::Runs,
                RecordField::Attempts,
                RecordField::Nodes,
                RecordField::ProviderTurns,
                RecordField::RuntimeRequests,
                RecordField::Subagents,
                RecordField::ProviderSessions,
                RecordField::Messages,
                RecordField::TurnItems,
            ],
            RecordFilter::default(),
        )
        .await?;

    let mut deleted = records.thread.clone();
    deleted.deleted_at = Some(deleted.deleted_at.unwrap_or(now));
    deleted.title_regeneration = Some(None);
    deleted.updated_at = now;
    let instance = deleted.provider_instance_id.clone();
    cx.emit(
        EventDraft::new(id.clone(), now, EventBody::ThreadDeleted(Box::new(deleted)))
            .instance(instance),
    );

    let runs = end_runs(cx, &id, &records, now);
    for draft in archive::dispose_cohorts(&runs, &records.subagents, now) {
        cx.emit(draft);
    }

    for session in &records.provider_sessions {
        // An errored session can still own a reusable live runtime.
        if session.status == SessionStatus::Stopped {
            continue;
        }
        let mut draft = EventDraft::new(
            id.clone(),
            now,
            EventBody::ProviderSessionDetached(Box::new(ProviderSessionDetached {
                provider_session_id: session.id.clone(),
                detached_at: now,
                reason: Some(Some("Thread deleted.".to_owned())),
            })),
        )
        .instance(session.provider_instance_id.clone());
        draft.driver = Some(session.driver.clone());
        cx.emit(draft);
        cx.effect(
            command,
            &format!("provider-session.detach:{}", session.id),
            EffectRequest::SessionDetach {
                provider_session_id: session.id.clone(),
                detail: Some("Thread deleted.".to_owned()),
                revoke_mcp_credential: Some(true),
                handoff_provider_thread: None,
                handoff_run_id: None,
            },
        );
    }
    cx.effect(
        command,
        "scheduled-tasks.cleanup",
        EffectRequest::ScheduledTasksCleanup,
    );
    cx.effect(command, "terminal.cleanup", EffectRequest::TerminalCleanup);
    cx.effect(command, "preview.cleanup", EffectRequest::PreviewCleanup);
    let attachment_ids = attachment_ids(&records);
    if !attachment_ids.is_empty() {
        cx.effect(
            command,
            "attachment.cleanup",
            EffectRequest::AttachmentCleanup {
                attachment_ids,
                skip_referenced: None,
            },
        );
    }
    cx.effect(
        command,
        "thread-content.purge",
        EffectRequest::ThreadContentPurge,
    );
    Ok(())
}

/// Cancels the active runs and their work, and gives back the runs as they
/// now are.
fn end_runs(
    cx: &mut Decide<'_>,
    id: &ThreadId,
    records: &ThreadRecords,
    now: Timestamp,
) -> Vec<Run> {
    let event = |body| EventDraft::new(id.clone(), now, body);
    let mut runs = records.runs.clone();
    let mut active: Vec<&Run> = Vec::new();
    for (run, updated) in records.runs.iter().zip(&mut runs) {
        if !matches!(
            run.status,
            RunStatus::Preparing
                | RunStatus::Queued
                | RunStatus::Starting
                | RunStatus::Running
                | RunStatus::Waiting
        ) {
            continue;
        }
        active.push(run);
        updated.status = RunStatus::Cancelled;
        updated.queue_position = Some(None);
        updated.completed_at = Some(now);
        cx.emit(
            event(EventBody::RunUpdated(Box::new(updated.clone())))
                .run(run.id.clone())
                .instance(run.provider_instance_id.clone()),
        );
    }
    let active_run = |run_id: Option<&talia_model::RunId>| {
        active.iter().copied().find(|run| Some(&run.id) == run_id)
    };
    for attempt in &records.attempts {
        let Some(run) = active_run(Some(&attempt.run_id)) else {
            continue;
        };
        if !matches!(
            attempt.status,
            AttemptStatus::Pending | AttemptStatus::Running
        ) {
            continue;
        }
        let mut attempt = attempt.clone();
        attempt.status = AttemptStatus::Cancelled;
        attempt.completed_at = Some(now);
        let (run_id, node_id) = (attempt.run_id.clone(), attempt.root_node_id.clone());
        cx.emit(
            event(EventBody::RunAttemptUpdated(Box::new(attempt)))
                .run(run_id)
                .node(node_id)
                .instance(run.provider_instance_id.clone()),
        );
    }
    for node in &records.nodes {
        let Some(run) = active_run(node.run_id.as_ref()) else {
            continue;
        };
        if !matches!(
            node.status,
            NodeStatus::Pending | NodeStatus::Running | NodeStatus::Waiting
        ) {
            continue;
        }
        let mut node = node.clone();
        node.status = NodeStatus::Cancelled;
        node.completed_at = Some(now);
        let node_id = node.id.clone();
        cx.emit(
            event(EventBody::NodeUpdated(Box::new(node)))
                .run(run.id.clone())
                .node(node_id)
                .instance(run.provider_instance_id.clone()),
        );
    }
    for turn in &records.provider_turns {
        let run = records
            .attempts
            .iter()
            .find(|attempt| Some(&attempt.id) == turn.run_attempt_id.as_ref())
            .and_then(|attempt| active_run(Some(&attempt.run_id)));
        let Some(run) = run else {
            continue;
        };
        if !matches!(turn.status, TurnStatus::Pending | TurnStatus::Running) {
            continue;
        }
        let mut turn = turn.clone();
        turn.status = TurnStatus::Cancelled;
        turn.completed_at = Some(now);
        let node_id = turn.node_id.clone();
        cx.emit(
            event(EventBody::ProviderTurnUpdated(Box::new(turn)))
                .run(run.id.clone())
                .node(node_id)
                .instance(run.provider_instance_id.clone()),
        );
    }
    for request in &records.runtime_requests {
        if request.status != RequestStatus::Pending {
            continue;
        }
        let mut request = request.clone();
        request.status = RequestStatus::Cancelled;
        request.response_capability = ResponseCapability::NotResumable(NotResumable {
            r#type: Default::default(),
            reason: "The thread was deleted.".to_owned(),
        });
        request.resolved_at = Some(now);
        let node_id = request.node_id.clone();
        cx.emit(event(EventBody::RuntimeRequestUpdated(Box::new(request))).node(node_id));
    }
    runs
}

/// The files the thread's messages and answers hold.
fn attachment_ids(records: &ThreadRecords) -> Vec<String> {
    let sent = records
        .messages
        .iter()
        .flat_map(|message| &message.attachments)
        .map(talia_contracts::stored::to_value);
    let answered = records.turn_items.iter().filter_map(|item| match item {
        TurnItem::UserInputRequest(item) => value(&item.question_answer),
        _ => None,
    });
    let answered = answered
        .flat_map(|answer| answer.attachments_by_question_id.values().flatten())
        .map(talia_contracts::stored::to_value);
    let mut ids: Vec<String> = Vec::new();
    for attachment in sent.chain(answered).flatten() {
        if let Some(id) = attachment["id"].as_str()
            && !ids.iter().any(|known| known == id)
        {
            ids.push(id.to_owned());
        }
    }
    ids
}
