//! Messages that a turn took and never read (`requeueUnreadSteers`,
//! `Orchestrator.ts:4229-4392`). The agent confirms what it reads; what it did
//! not confirm when its turn ended is sent again, as a queued run in the place
//! the message would have had without the turn.

use std::collections::HashMap;

use talia_contracts::{
    OrchestrationV2CommandMessageDispatch as MessageDispatch,
    OrchestrationV2CommandMessageDispatchDelegatedCompletion as SentCompletion,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeQueueAfterActive as QueueAfterActive,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSystemNotice as Notice,
    OrchestrationV2TurnItemUserMessage as UserMessage, lit,
};
use talia_kernel::{DispatchError, EffectRequest, RecordFilter, ThreadGuard};
use talia_model::*;
use talia_rules as rules;

use crate::Queue;
use crate::common::{optional, projection, value};

/// The place of one message, and what to send.
struct Placed {
    /// The runs up to this one were queued before the message.
    after_run: u64,
    item_ordinal: u64,
    run: Run,
    message: Message,
    /// The model it was sent for.
    selection: Option<ModelSelection>,
}

impl Queue {
    /// `run_ids` limits it to the messages of these runs.
    pub(crate) async fn requeue_unread(
        &self,
        lock: &ThreadGuard,
        run_ids: Option<Vec<Option<RunId>>>,
    ) -> Result<(), DispatchError> {
        let mut placed = self.place_unread(lock.thread_id(), run_ids).await?;
        // Each one starts the queue once it is stored, so earlier places go
        // first.
        placed.sort_by_key(|placed| (placed.after_run, placed.item_ordinal));
        for placed in placed {
            let message_id = placed.message.id.clone();
            if let Err(error) = self.send_again(lock, placed).await {
                tracing::warn!(
                    thread_id = %lock.thread_id(),
                    %message_id,
                    error = &error as &dyn std::error::Error,
                    "failed to requeue an unread steer"
                );
            }
        }
        Ok(())
    }

    /// The same after a restart, for every thread that has some. The server
    /// starts whatever fails here.
    pub(crate) async fn recover_unread(&self) {
        let threads = { self.services().reads.get() }.threads_with_unread_steers();
        let threads = threads.await.unwrap_or_else(|error| {
            let error = &error as &dyn std::error::Error;
            tracing::warn!(error, "failed to inspect unread steers during recovery");
            Vec::new()
        });
        for thread_id in threads {
            let lock = { self.services().dispatcher.get() }
                .lock_thread(&thread_id)
                .await;
            if let Err(error) = self.requeue_unread(&lock, None).await {
                let error = &error as &dyn std::error::Error;
                tracing::warn!(%thread_id, error, "failed to requeue an unread steer during recovery");
            }
        }
    }

    /// Where the unread messages go. The ones a Stop reached go nowhere.
    async fn place_unread(
        &self,
        thread_id: &ThreadId,
        run_ids: Option<Vec<Option<RunId>>>,
    ) -> Result<Vec<Placed>, DispatchError> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_message", "notification"]),
            turn_item_statuses: Some(vec!["pending"]),
            turn_item_run_ids: run_ids,
            ..Default::default()
        };
        let items = self.read(thread_id, &[RecordField::TurnItems], filter);
        let mut unread = items.await?.turn_items;
        unread.retain(rules::is_unread_steer);
        if unread.is_empty() {
            return Ok(Vec::new());
        }
        // A notification's item does not name its message, but has an id
        // derived from it.
        let named = unread.iter().map(|item| match item {
            TurnItem::UserMessage(item) => Some(item.message_id.clone()),
            _ => None,
        });
        let filter = match named.collect::<Option<Vec<_>>>() {
            Some(message_ids) => RecordFilter {
                message_ids: Some(message_ids),
                ..Default::default()
            },
            None => RecordFilter {
                message_run_ids: Some(unread.iter().filter_map(run_of).cloned().collect()),
                message_roles: Some(vec!["user"]),
                ..Default::default()
            },
        };
        let fields = &[RecordField::Runs, RecordField::Messages];
        let records = self.read(thread_id, fields, filter).await?;
        let messages: HashMap<TurnItemId, &Message> = { records.messages.iter() }
            .map(|message| (derive::user_turn_item(&message.id), message))
            .collect();
        let message_ids: Vec<MessageId> = { unread.iter() }
            .filter_map(|item| messages.get(id_of(item)?).map(|message| message.id.clone()))
            .collect();
        let first = { self.services().reads.get() }.first_steers(thread_id, &message_ids);
        let first = first.await.map_err(|error| projection(thread_id, error))?;

        let mut placed = Vec::new();
        for item in unread {
            let run = run_of(&item).and_then(|id| records.runs.iter().find(|run| run.id == *id));
            let message = id_of(&item).and_then(|id| messages.get(id));
            let (Some(run), Some(message)) = (run, message) else {
                continue;
            };
            if message.run_id.as_ref() != Some(&run.id)
                || rules::is_active_run(run)
                || self.awaits_capture(run).await?
            {
                continue;
            }
            let item_ordinal = match item {
                // Stop drops what the user sent into the turn. The result of a
                // launch joins the held queue instead.
                TurnItem::UserMessage(item) => {
                    if self.stop_reached(run).await? {
                        self.drop_unread(run, *item, &message.text).await?;
                        continue;
                    }
                    item.ordinal
                }
                TurnItem::Notification(item) => item.ordinal,
                _ => continue,
            };
            let steer = first.iter().find_map(|effect| match &effect.request {
                EffectRequest::TurnSteer {
                    message_id,
                    model_selection,
                    steer_follow_up_after_run_ordinal,
                    ..
                } if *message_id == message.id => {
                    Some((model_selection.clone(), *steer_follow_up_after_run_ordinal))
                }
                _ => None,
            });
            let (selection, after) = steer.unwrap_or_default();
            let last = records.runs.iter().map(|run| run.ordinal).max();
            // A queued message that was sent into the turn stays behind only
            // the runs queued before its own.
            let own = { records.runs.iter() }.filter(|run| run.user_message_id == message.id);
            let after_run = own
                .map(|run| run.ordinal.saturating_sub(1))
                .chain(after.or(last))
                .min();
            placed.push(Placed {
                after_run: after_run.unwrap_or(0),
                item_ordinal,
                run: run.clone(),
                message: (*message).clone(),
                selection,
            });
        }
        Ok(placed)
    }

    /// `hasRunInterruptRequest`.
    async fn stop_reached(&self, run: &Run) -> Result<bool, DispatchError> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_run_id: Some(run.id.clone()),
            ..Default::default()
        };
        let marks = self.read(&run.thread_id, &[RecordField::TurnItems], filter);
        Ok(marks.await?.turn_items.iter().any(|item| {
            matches!(item, TurnItem::RunInterruptRequest(mark) if mark.status != ItemStatus::Cancelled)
        }))
    }

    /// Nobody knows whether the agent read it before the Stop, so the thread
    /// says that.
    async fn drop_unread(
        &self,
        run: &Run,
        mut item: UserMessage,
        text: &str,
    ) -> Result<(), DispatchError> {
        let now = self.now();
        let message_id = &item.message_id;
        let notice = Notice {
            id: derive::run_signal_turn_item(&run.id, &format!("unread-steer:{message_id}")),
            thread_id: run.thread_id.clone(),
            run_id: Some(run.id.clone()),
            node_id: item.node_id.clone(),
            provider_thread_id: item.provider_thread_id.clone(),
            provider_turn_id: item.provider_turn_id.clone(),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: item.ordinal,
            status: ItemStatus::Completed,
            title: Some("Steer delivery not confirmed".to_owned()),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: lit::SystemNotice,
            message: format!(
                "The agent did not confirm reading your steer before Stop. It may not have been delivered. Resend it if needed: \"{text}\""
            ),
            level: None,
            mcp_sign_in: None,
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
        };
        let node = item.node_id.clone();
        item.status = ItemStatus::Cancelled;
        item.completed_at = Some(now);
        item.updated_at = now;
        let items = [
            TurnItem::UserMessage(Box::new(item)),
            TurnItem::SystemNotice(Box::new(notice)),
        ];
        let events = items.map(|item| {
            let body = EventBody::TurnItemUpdated(Box::new(item));
            let mut event = EventDraft::new(run.thread_id.clone(), now, body)
                .run(run.id.clone())
                .instance(run.provider_instance_id.clone());
            event.node_id = node.clone();
            event
        });
        self.write(&run.thread_id, events.into(), Vec::new()).await
    }

    async fn send_again(&self, lock: &ThreadGuard, placed: Placed) -> Result<(), DispatchError> {
        let suffix = format!("{}:{}", placed.run.id, placed.message.id);
        let command = |what: &str| {
            CommandId::new(format!("command:{what}:{suffix}"))
                .map_err(|error| projection(lock.thread_id(), error))
        };
        let (first, second) = (command("unread-steer")?, command("unread-steer-retry")?);
        let follow_up = follow_up(placed, first);
        let dispatcher = self.services().dispatcher.get();
        let send = async |message: MessageDispatch| {
            let command = Command::from(ClientCommand::MessageDispatch(Box::new(message)));
            dispatcher.dispatch_held(lock, command).await.map(drop)
        };
        let mut again = true;
        loop {
            let sent = match send(follow_up.clone()).await {
                // Older servers recorded a failed plan for good. Only that may
                // use the second id, and always the same one.
                Err(DispatchError::PreviouslyRejected { .. }) => {
                    let command_id = second.clone();
                    send(MessageDispatch {
                        command_id,
                        ..follow_up.clone()
                    })
                    .await
                }
                sent => sent,
            };
            match sent {
                Err(DispatchError::Projection { .. }) if again => again = false,
                sent => return sent,
            }
        }
    }
}

fn run_of(item: &TurnItem) -> Option<&RunId> {
    match item {
        TurnItem::UserMessage(item) => item.run_id.as_ref(),
        TurnItem::Notification(item) => item.run_id.as_ref(),
        _ => None,
    }
}

fn id_of(item: &TurnItem) -> Option<&TurnItemId> {
    match item {
        TurnItem::UserMessage(item) => Some(&item.id),
        TurnItem::Notification(item) => Some(&item.id),
        _ => None,
    }
}

fn follow_up(placed: Placed, command_id: CommandId) -> MessageDispatch {
    let Placed {
        after_run,
        run,
        message,
        selection,
        ..
    } = placed;
    let follows_thread =
        value(&message.follows_thread_selection).is_some() || rules::is_launch_completion(&message);
    let selection = selection.unwrap_or(run.model_selection);
    let completion = value(&message.delegated_completion).map(|completion| SentCompletion {
        parent_run_id: completion.parent_run_id.clone(),
        generation: completion.generation,
        task_ids: completion.task_ids.clone(),
    });
    MessageDispatch {
        r#type: lit::MessageDispatch,
        command_id,
        thread_id: run.thread_id,
        message_id: message.id,
        steer_follow_up_of_run_id: Some(Some(run.id)),
        steer_follow_up_after_run_ordinal: Some(Some(after_run)),
        model_selection: (!follows_thread).then_some(Some(selection)),
        text: message.text,
        context: optional(&message.context),
        attachments: message.attachments,
        delegated_completion: completion.map(Some),
        notification: optional(&message.notification),
        dispatch_mode: DispatchMode::QueueAfterActive(QueueAfterActive {
            r#type: lit::QueueAfterActive,
        }),
        created_by: message.created_by,
        creation_source: message.creation_source,
        scheduled_task_id: optional(&message.scheduled_task_id),
        sender_thread_id: optional(&message.sender_thread_id),
        linked_sender: optional(&message.linked_sender),
        guest_message_id: None,
        idle_compaction: None,
        retry_of_run_id: optional(&message.retry_of_run_id),
        done_task_ids: None,
        fresh_context: None,
        output_schema: None,
        title_seed: None,
        source_plan_ref: None,
        restart_continuation_of_run_id: None,
        usage_limit_continuation_of_run_id: None,
        manual_continuation_of_run_id: None,
        usage_limit_recovery_request_id: None,
        delivery_intent: None,
        explicit_queue: None,
    }
}
