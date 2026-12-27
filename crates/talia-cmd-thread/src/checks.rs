//! What each command checks against the thread's records before it may apply.

use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ConversationMessageRole as Role,
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, cause};
use talia_model::{
    ClientCommand, Command, Message, MessageId, RecordField, Run, RunStatus, Thread, ThreadRecords,
    Timestamp, TurnItem,
};
use talia_rules::{idle_compaction_of, latest_executed_run};

use crate::helpers::{parse_time, refuse, value};
use crate::updates::Computed;
use crate::{limits, presented, work};

/// The checks that run before the sessions are looked at.
pub(crate) async fn before_update(
    cx: &mut Decide<'_>,
    command: &Command,
    client: &ClientCommand,
) -> Result<(), DispatchError> {
    if let ClientCommand::ThreadSettle(settle) = client {
        self::settle(cx, command, settle).await?;
    }
    Ok(())
}

async fn messages(
    cx: &Decide<'_>,
    command: &Command,
    ids: Vec<MessageId>,
) -> Result<Vec<Message>, DispatchError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let filter = RecordFilter {
        message_ids: Some(ids.clone()),
        ..RecordFilter::default()
    };
    let mut records = cx
        .records(command.thread_id(), &[RecordField::Messages], filter)
        .await?;
    records.messages.retain(|message| ids.contains(&message.id));
    Ok(records.messages)
}

fn queued(runs: &[Run]) -> impl Iterator<Item = &Run> {
    runs.iter().filter(|run| run.status == RunStatus::Queued)
}

/// Refuses a settle that would end something, then answers the questions left
/// open and drops the queued messages nobody typed.
async fn settle(
    cx: &mut Decide<'_>,
    command: &Command,
    settle: &talia_contracts::OrchestrationV2CommandThreadSettle,
) -> Result<(), DispatchError> {
    let id = command.thread_id().clone();
    let records = cx
        .records(
            &id,
            &[
                RecordField::Runs,
                RecordField::RuntimeRequests,
                RecordField::ProviderThreads,
                RecordField::TurnItems,
            ],
            RecordFilter {
                turn_item_types: Some(vec!["command_execution", "dynamic_tool", "subagent"]),
                turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
                ..RecordFilter::default()
            },
        )
        .await?;
    if let Some(expected) = &settle.expected_latest_run_id {
        let latest = records.runs.iter().max_by_key(|run| run.ordinal);
        if latest.is_none() || latest.map(|run| &run.id) != expected.as_ref() {
            return Err(refuse(
                cx,
                command,
                "The thread received another run before settlement.",
            ));
        }
    }
    let ids = queued(&records.runs)
        .map(|run| run.user_message_id.clone())
        .collect();
    let automatic: Vec<MessageId> = messages(cx, command, ids)
        .await?
        .into_iter()
        .filter(|message| {
            message.role == Role::User
                && (message.created_by != Actor::User
                    || message.scheduled_task_id.is_some()
                    || message.notification.is_some()
                    || message.delegated_completion.is_some())
        })
        .map(|message| message.id)
        .collect();

    let running = records.runs.iter().any(talia_rules::is_active_run);
    let user_queued = queued(&records.runs).any(|run| !automatic.contains(&run.user_message_id));
    let blocking_request = work::pending_requests(&records.runtime_requests).any(|request| {
        !work::is_user_input(request)
            || !matches!(request.response_capability, ResponseCapability::Message(_))
    });
    let thread = crate::helpers::load_thread(cx, &id).await?;
    let held = || {
        work::background_work_holds_completion(
            &records.runs,
            &records.provider_threads,
            thread.active_provider_thread_id.as_ref(),
            &records.turn_items,
        )
    };
    let blocker = if blocking_request {
        Some("is waiting on an approval or question. Answer it before settling.")
    } else if running {
        Some("is still running. Stop it before settling.")
    } else if user_queued {
        Some("has a queued message. Send it or remove it from the queue before settling.")
    } else if held() {
        Some(
            "is still running background agents or commands, and settling would end them. Wait for them to finish, or press Stop, then settle.",
        )
    } else {
        None
    };
    if let Some(blocker) = blocker {
        return Err(refuse(cx, command, format!("Thread {id} {blocker}")));
    }

    let requests: Vec<Value> = work::pending_requests(&records.runtime_requests)
        .map(|request| {
            json!({
                "type": "runtime-request.respond",
                "commandId": command.command_id(),
                "threadId": id,
                "requestId": request.id,
                "decision": "cancel",
            })
        })
        .collect();
    let runs = queued(&records.runs)
        .filter(|run| automatic.contains(&run.user_message_id))
        .map(|run| {
            json!({
                "type": "queued-run.cancel",
                "commandId": command.command_id(),
                "threadId": id,
                "runId": run.id,
            })
        });
    cx.dispose_whole_cohort = true;
    for nested in requests.into_iter().chain(runs) {
        let nested: ClientCommand = serde_json::from_value(nested)
            .map_err(|error| cx.fail(command, cause(error.to_string())))?;
        cx.nested(&Command::from(nested)).await?;
    }
    cx.dispose_whole_cohort = false;
    Ok(())
}

/// The checks upstream makes against the time of the update.
pub(crate) async fn at_time(
    cx: &Decide<'_>,
    command: &Command,
    client: &ClientCommand,
    thread: &Thread,
    now: Timestamp,
    computed: &mut Computed,
) -> Result<(), DispatchError> {
    match client {
        ClientCommand::ThreadMetadataUpdate(update) => {
            if let Some(recovery) = value(&update.limit_recovery) {
                limit_recovery(cx, command, thread, recovery, now).await?;
            }
        }
        ClientCommand::ThreadUnsettle(unsettle) => {
            if let Some(anchor) = &unsettle.restore_unsettled_at {
                computed.restore_unsettled_at = Some(match anchor {
                    None => None,
                    Some(text) => Some(parse_time(text).ok_or_else(|| {
                        refuse(
                            cx,
                            command,
                            format!(
                                "Thread {} unsettle anchor {text} is not a valid time.",
                                command.thread_id()
                            ),
                        )
                    })?),
                });
            }
        }
        ClientCommand::ThreadSnooze(snooze) => {
            let records = cx
                .records(
                    command.thread_id(),
                    &[RecordField::Runs, RecordField::RuntimeRequests],
                    RecordFilter::default(),
                )
                .await?;
            let id = command.thread_id();
            let until = parse_time(&snooze.snoozed_until).filter(|until| *until > now);
            let Some(until) = until else {
                return Err(refuse(
                    cx,
                    command,
                    format!(
                        "Thread {id} snooze wake time {} is not in the future.",
                        snooze.snoozed_until
                    ),
                ));
            };
            if let Some(blocker) = snooze_blocker(cx, command, &records).await? {
                return Err(refuse(
                    cx,
                    command,
                    format!("Thread {id} {blocker} and cannot be snoozed."),
                ));
            }
            computed.snoozed_until = Some(until);
        }
        ClientCommand::ThreadMarkUnread(_) => {
            let completed = latest_run_completed_at(cx, command, thread).await?;
            let Some(completed) = completed else {
                return Err(refuse(
                    cx,
                    command,
                    format!(
                        "Thread {} has no completed run to mark unread.",
                        command.thread_id()
                    ),
                ));
            };
            computed.unread_visited_at = Timestamp::from_epoch_millis(completed.epoch_millis() - 1);
        }
        _ => {}
    }
    Ok(())
}

/// Why the thread may not sleep (`snoozeBlocker`). Reads its runs and requests.
pub(crate) async fn snooze_blocker(
    cx: &Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
) -> Result<Option<&'static str>, DispatchError> {
    let pending_approval = work::pending_requests(&records.runtime_requests)
        .any(|request| !work::is_user_input(request));
    Ok(if pending_approval {
        Some("has a pending approval")
    } else if has_queued_run(cx, command, &records.runs).await? {
        Some("has a queued run")
    } else {
        None
    })
}

/// A message a person queued that is not waiting for a usage limit to reset.
async fn has_queued_run(
    cx: &Decide<'_>,
    command: &Command,
    runs: &[Run],
) -> Result<bool, DispatchError> {
    let ids = queued(runs)
        .map(|run| run.user_message_id.clone())
        .collect();
    let automatic: Vec<MessageId> = messages(cx, command, ids)
        .await?
        .into_iter()
        .filter(|message| {
            message.notification.is_some()
                || message.delegated_completion.is_some()
                || message.scheduled_task_id.is_some()
        })
        .map(|message| message.id)
        .collect();
    let users: Vec<&Run> = queued(runs)
        .filter(|run| !automatic.contains(&run.user_message_id))
        .collect();
    if users.is_empty() {
        return Ok(false);
    }
    let Some(latest) = latest_executed_run(runs).filter(|run| run.status == RunStatus::Failed)
    else {
        return Ok(true);
    };
    let records = cx
        .records(
            command.thread_id(),
            &[RecordField::TurnItems, RecordField::ProviderSessions],
            RecordFilter {
                turn_item_types: Some(vec!["error"]),
                turn_item_run_ids: Some(vec![Some(latest.id.clone())]),
                ..RecordFilter::default()
            },
        )
        .await?;
    Ok(!users.iter().all(|run| {
        limits::holds_queue(
            runs,
            &records.turn_items,
            &records.provider_sessions,
            &run.provider_instance_id,
        )
    }))
}

async fn limit_recovery(
    cx: &Decide<'_>,
    command: &Command,
    thread: &Thread,
    recovery: &talia_contracts::OrchestrationV2LimitRecoveryUpdate,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let records = cx
        .records(
            command.thread_id(),
            &[
                RecordField::Runs,
                RecordField::RuntimeRequests,
                RecordField::TurnItems,
            ],
            RecordFilter {
                turn_item_types: Some(vec!["error"]),
                ..RecordFilter::default()
            },
        )
        .await?;
    let run = limits::blocked_run(&records.runs, &records.turn_items, None);
    let reset_at =
        run.and_then(|run| limits::recovery_reset_at(run, &records.runs, &records.turn_items));
    let reset = parse_time(&recovery.reset_at);
    let no = |why: &str| Err(refuse(cx, command, why));
    if value(&recovery.snooze) == Some(&true) && reset.is_some_and(|reset| reset <= now) {
        return no("The reset time has passed. Retry the thread manually.");
    }
    if thread.settled_override
        == Some(talia_contracts::OrchestrationV2AppThreadSettledOverride::Settled)
    {
        return no("The thread is settled. Un-settle it to resume at the reset.");
    }
    if reset.is_none()
        || thread.archived_at.is_some()
        || run.map(|run| &run.id) != Some(&recovery.run_id)
        || reset_at.as_deref() != Some(recovery.reset_at.as_str())
        || work::pending_requests(&records.runtime_requests)
            .next()
            .is_some()
    {
        return no("The provider limit changed before recovery could be configured.");
    }
    Ok(())
}

/// The `latestRunCompletedAt` of the thread's list row.
async fn latest_run_completed_at(
    cx: &Decide<'_>,
    command: &Command,
    thread: &Thread,
) -> Result<Option<Timestamp>, DispatchError> {
    let records = cx
        .records(
            command.thread_id(),
            &[
                RecordField::Runs,
                RecordField::Messages,
                RecordField::TurnItems,
                RecordField::ProviderSessions,
            ],
            // What a usage limit and a failed compaction left, not every step.
            RecordFilter {
                turn_item_types: Some(vec!["error", "compaction"]),
                ..RecordFilter::default()
            },
        )
        .await?;
    // The server's own idle compactions stay out of the list unless they fail.
    let silent = |run: &Run| {
        run.status != RunStatus::Failed
            && records
                .messages
                .iter()
                .any(|message| message.id == run.user_message_id && is_idle_compaction(message))
            && !records.turn_items.iter().any(|item| {
                matches!(item, TurnItem::Compaction(item)
                    if item.run_id.as_ref() == Some(&run.id) && item.status == ItemStatus::Failed)
            })
    };
    let runs: Vec<Run> = records
        .runs
        .iter()
        .filter(|run| !silent(run))
        .cloned()
        .collect();
    let session = records
        .provider_sessions
        .iter()
        .filter(|session| session.provider_instance_id == thread.provider_instance_id)
        .min_by_key(|session| std::cmp::Reverse(session.updated_at));
    Ok(presented::latest_run(&runs, &records.turn_items, session).and_then(|run| run.completed_at))
}

fn is_idle_compaction(message: &Message) -> bool {
    idle_compaction_of(
        &message.text,
        &message.attachments,
        value(&message.idle_compaction).copied(),
        message.created_by == Actor::Agent
            && message.creation_source == talia_contracts::OrchestrationV2CreationSource::Server,
    )
    .is_some()
}
