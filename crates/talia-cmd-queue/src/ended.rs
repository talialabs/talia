//! What follows when a run ends (`handleRunUpdate`,
//! `Orchestrator.ts:20033-20146`), and what a sender hears of a steer it sent
//! into the run.

use async_trait::async_trait;
use talia_contracts::{
    ChatAttachment, OrchestrationMessageContextRecordsItem as ContextRecord,
    OrchestrationV2Actor as Actor, OrchestrationV2AppThreadTitleRegeneration as Regeneration,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeQueueAfterActive as QueueAfterActive,
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2Notification as Notification,
    OrchestrationV2NotificationSource as NotificationSource,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    OrchestrationV2NotificationSourceSystem as SystemSource,
    OrchestrationV2TurnItemStatus as TurnItemStatus,
    OrchestrationV2UserMessageInputIntent as InputIntent, lit,
};
use talia_kernel::{
    Cause, DispatchError, EffectRequest, PendingEffect, Reactor, ReadError, RecordFilter,
    ThreadGuard, TitleKind, cause,
};
use talia_model::*;
use talia_prims::js;
use talia_rules::{self as rules, TurnItemFields};

use crate::Queue;
use crate::common::{capture_effect, is_held, projection, run_updated, value};
use crate::start::Options;

/// The id of an attachment that is a recording.
fn voice_id(attachment: &ChatAttachment) -> Option<&str> {
    let (id, name, mime, size) = match attachment {
        ChatAttachment::ChatFileAttachment(file) => {
            (&file.id, &file.name, &file.mime_type, file.size_bytes)
        }
        ChatAttachment::ChatUnknownAttachment(file) => {
            (&file.id, &file.name, &file.mime_type, file.size_bytes)
        }
        // A picture's media type is never a recording's.
        ChatAttachment::ChatImageAttachment(_) => return None,
    };
    rules::is_voice_message(name, mime, size).then_some(id.as_str())
}

/// Whether the message is recordings and nothing written beside them.
fn is_spoken_only(message: &Message) -> bool {
    let voices: Option<Vec<&str>> = message.attachments.iter().map(voice_id).collect();
    let Some(voices) = voices.filter(|voices| !voices.is_empty()) else {
        return false;
    };
    // The composer puts an inline chip for each recording in the text; only those
    // count as empty.
    let records = value(&message.context).map(|context| context.records.iter());
    let chips: Vec<&str> = records
        .into_iter()
        .flatten()
        .filter_map(|record| match record {
            ContextRecord::FileContextRecord(file)
                if voices.contains(&file.attachment_id.as_str()) =>
            {
                Some(file.context_id.as_str())
            }
            _ => None,
        })
        .collect();
    let mut prose = String::new();
    let mut read = 0;
    for reference in rules::collect_composer_context_references(&message.text) {
        prose.push_str(&message.text[read..reference.start]);
        if reference.kind != "file" || !chips.contains(&reference.context_id) {
            prose.push_str(reference.source);
        }
        read = reference.end;
    }
    prose.push_str(&message.text[read..]);
    let prose = js::trim(&prose);
    prose.is_empty() || rules::is_attachment_only_bootstrap_prompt(prose)
}

/// What the sender of a steer that may not have arrived is told.
fn dropped_notice(
    thread_id: &ThreadId,
    message: &Message,
    sender: &ThreadId,
) -> Result<MessageCommand, DispatchError> {
    let key = format!("{thread_id}:{}", message.id);
    let command_id = CommandId::new(format!("server:dropped-steer:{key}"))
        .map_err(|error| projection(sender, error))?;
    let message_id = MessageId::new(format!("message:dropped-steer:{key}"))
        .map_err(|error| projection(sender, error))?;
    let summary = "Steer delivery not confirmed".to_owned().try_into();
    let notification = Notification {
        source: NotificationSource::System(SystemSource {
            kind: lit::System,
            launched_thread_id: None,
        }),
        source_run_id: None,
        outcome: Outcome::Unknown,
        summary: summary.map_err(|error| projection(sender, error))?,
        detail: None,
    };
    let text = format!(
        "Your steer to thread {thread_id} may not have been delivered: Stop ended its turn before the agent confirmed reading it, though the agent may already have acted on it. Read that thread with t3_thread_read before you send it again with t3_thread_send: \"{}\"",
        message.text
    );
    Ok(MessageCommand {
        r#type: lit::MessageDispatch,
        command_id,
        thread_id: sender.clone(),
        message_id,
        text,
        attachments: Vec::new(),
        notification: Some(Some(notification)),
        dispatch_mode: DispatchMode::QueueAfterActive(QueueAfterActive {
            r#type: lit::QueueAfterActive,
        }),
        created_by: Actor::Agent,
        creation_source: CreationSource::Server,
        context: None,
        model_selection: None,
        delegated_completion: None,
        scheduled_task_id: None,
        sender_thread_id: None,
        linked_sender: None,
        guest_message_id: None,
        idle_compaction: None,
        fresh_context: None,
        output_schema: None,
        title_seed: None,
        source_plan_ref: None,
        restart_continuation_of_run_id: None,
        usage_limit_continuation_of_run_id: None,
        manual_continuation_of_run_id: None,
        retry_of_run_id: None,
        done_task_ids: None,
        steer_follow_up_of_run_id: None,
        steer_follow_up_after_run_ordinal: None,
        usage_limit_recovery_request_id: None,
        delivery_intent: None,
        explicit_queue: None,
    })
}

fn is_over(run: &Run) -> bool {
    rules::delegated_task_terminal_status(run.status).is_some()
}

/// The run that a person asks to stop with this item.
fn asks_to_stop(item: &TurnItem) -> Option<&RunId> {
    match item {
        TurnItem::RunInterruptRequest(item) => item.run_id.as_ref(),
        _ => None,
    }
}

#[async_trait]
impl Reactor for Queue {
    fn name(&self) -> &'static str {
        "queue"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        // These are delegation's, taken in this queue so that they come behind
        // what a run's end does (`Orchestrator.ts:20300-20311`).
        if matches!(
            event.event.body,
            EventBody::SubagentUpdated(_) | EventBody::ProviderThreadUpdated(_)
        ) {
            let delegation = self.services().delegation.get();
            return delegation.is_some_and(|it| it.settles_child_work(event));
        }
        // What startup repairs is not news; it starts the queues itself.
        let repaired = { event.command_id.as_ref() }
            .is_some_and(|id| id.as_str().starts_with("command:runtime-reconcile:"));
        match &event.event.body {
            EventBody::RunUpdated(run) => is_over(run) && !repaired,
            EventBody::TurnItemUpdated(item) => asks_to_stop(item).is_some(),
            _ => false,
        }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let run = match &event.event.body {
            EventBody::RunUpdated(run) => run,
            // A failed continuation that a Stop reaches before its next try is
            // not updated any more (`Orchestrator.ts:19669-19684`).
            EventBody::TurnItemUpdated(item) => {
                return match asks_to_stop(item) {
                    Some(run) => {
                        { self.end_stopped_load(&event.event.thread_id, run).await }.map_err(cause)
                    }
                    None => Ok(()),
                };
            }
            EventBody::SubagentUpdated(_) | EventBody::ProviderThreadUpdated(_) => {
                let child = &event.event.thread_id;
                return match self.services().delegation.get() {
                    Some(it) => it.child_work_settled(child).await.map_err(cause),
                    None => Ok(()),
                };
            }
            _ => return Ok(()),
        };
        let queued = match self.awaits_capture(run).await.map_err(cause)? {
            true => {
                self.react_after_failed_capture(run.as_ref().clone());
                Ok(())
            }
            false => self.react(run, false).await,
        };
        // Outside this thread's lock: the hook takes the parent's.
        let parent = match self.services().delegation.get() {
            Some(delegation) => delegation.child_run_ended(&run.thread_id, run).await,
            None => Ok(()),
        };
        queued.and(parent).map_err(cause)
    }
}

impl Queue {
    /// A capture that succeeds repeats the run's update; one that fails says
    /// nothing, so wait for it.
    fn react_after_failed_capture(&self, run: Run) {
        if !self.captures().insert(run.id.clone()) {
            return;
        }
        let queue = self.clone();
        self.later(async move {
            let outbox = queue.services().outbox.get();
            let ended = outbox.wait_settled(&capture_effect(&run.id)).await;
            queue.captures().remove(&run.id);
            let result = match ended {
                Ok(true) => queue.react(&run, true).await.map_err(cause),
                Ok(false) => Ok(()),
                Err(error) => Err(cause(error)),
            };
            if let Err(error) = result {
                tracing::warn!(
                    thread_id = %run.thread_id,
                    run_id = %run.id,
                    error = &*error as &dyn std::error::Error,
                    "failed to react to a failed checkpoint capture"
                );
            }
        });
    }

    async fn react(&self, run: &Run, after_failed_capture: bool) -> Result<(), DispatchError> {
        let thread_id = &run.thread_id;
        // Before the parent hears of the failure: a waiting continuation keeps its
        // task open.
        if let Some(source) = rules::continued_run(run) {
            let retried = match run.status {
                RunStatus::Failed => self.retry_continuation(run).await,
                _ => Ok(false),
            };
            let retried = retried.unwrap_or_else(|error| {
                tracing::warn!(
                    %thread_id,
                    run_id = %run.id,
                    error = &error as &dyn std::error::Error,
                    "failed to start a continuation again"
                );
                false
            });
            // The next try takes over what the load of this run kept at work.
            if !retried
                && matches!(run.status, RunStatus::Failed | RunStatus::Interrupted)
                && let Err(error) = self.end_restart_load(run, source).await
            {
                tracing::warn!(
                    %thread_id,
                    run_id = %run.id,
                    error = &error as &dyn std::error::Error,
                    "failed to end a restart load"
                );
            }
        }
        if let Some(delegation) = self.services().delegation.get()
            && let Err(error) = delegation.run_ended(run).await
        {
            tracing::warn!(
                %thread_id,
                run_id = %run.id,
                error = &error as &dyn std::error::Error,
                "failed to settle the wake of delegated tasks"
            );
        }
        if let Err(error) = self.retitle_voice_thread(run).await {
            tracing::warn!(
                %thread_id,
                run_id = %run.id,
                error = &error as &dyn std::error::Error,
                "failed to retitle a voice thread"
            );
        }
        let queued = self.go_on(run, after_failed_capture).await;
        // Outside this thread's lock: the notice takes the sender's.
        if let Err(error) = self.tell_dropped_senders(thread_id, &run.id).await {
            tracing::warn!(
                %thread_id,
                error = &error as &dyn std::error::Error,
                "failed to tell a sender its steer was dropped"
            );
        }
        queued
    }

    /// What the thread itself does when the run ended.
    async fn go_on(&self, run: &Run, after_failed_capture: bool) -> Result<(), DispatchError> {
        let thread_id = &run.thread_id;
        let lock = { self.services().dispatcher.get() }
            .lock_thread(thread_id)
            .await;
        if run.status == RunStatus::Completed {
            self.release_unattended_holds(&lock, &run.id).await?;
        }
        let ended = vec![Some(run.id.clone())];
        if let Err(error) = self.requeue_unread(&lock, Some(ended)).await {
            let error = &error as &dyn std::error::Error;
            tracing::warn!(%thread_id, error, "failed to read unread steers");
        }
        if after_failed_capture {
            // A newer run that ended since has its own reaction.
            let fields = &[RecordField::Runs];
            let runs = self
                .read(thread_id, fields, RecordFilter::default())
                .await?;
            let latest = rules::latest_started_run(&runs.runs);
            if latest.is_none_or(|latest| latest.id != run.id) {
                return Ok(());
            }
        }
        let options = Options {
            ended_run_id: Some(run.id.clone()),
            failed_run_id: (run.status == RunStatus::Failed).then(|| run.id.clone()),
            ..Default::default()
        };
        self.start(&lock, options).await.map(drop)
    }

    /// The title model cannot hear a voice message, so a thread opened by one is
    /// named from metadata alone. Once the first reply shows what was asked, it
    /// is titled again from the conversation (`retitleVoiceThread`,
    /// `Orchestrator.ts:4080-4147`).
    async fn retitle_voice_thread(&self, run: &Run) -> Result<(), DispatchError> {
        if run.status != RunStatus::Completed || run.ordinal != 1 {
            return Ok(());
        }
        let thread_id = &run.thread_id;
        let _lock = { self.services().dispatcher.get() }
            .lock_thread(thread_id)
            .await;
        let command_id = format!("command:voice-thread-title:{}", run.id);
        let command_id = CommandId::new(command_id).expect("the id has a prefix");
        let effect =
            rules::thread_title_generation_effect(&command_id, thread_id, TitleKind::Regenerate);
        let asked = { self.services().reads.get() }
            .stored_effect(&effect.id)
            .await;
        if asked
            .map_err(|error| projection(thread_id, error))?
            .is_some()
        {
            return Ok(());
        }
        let filter = RecordFilter {
            message_ids: Some(vec![run.user_message_id.clone()]),
            ..Default::default()
        };
        let records = self
            .read(thread_id, &[RecordField::Messages], filter)
            .await?;
        if !records.messages.first().is_some_and(is_spoken_only) {
            return Ok(());
        }
        let mut thread = records.thread;
        // `false`: title generation settled the seed; a pending request: one is
        // on its way. Anything else was chosen by the user or a launch and stays.
        if thread.title_renamed != Some(Some(false)) && value(&thread.title_regeneration).is_none()
        {
            return Ok(());
        }
        let now = self.now();
        thread.title_regeneration = Some(Some(Regeneration {
            request_id: command_id,
            started_at: now,
        }));
        thread.updated_at = now;
        let instance = thread.provider_instance_id.clone();
        let draft = EventDraft::new(
            thread_id.clone(),
            now,
            EventBody::ThreadMetadataUpdated(Box::new(thread)),
        );
        self.write(thread_id, vec![draft.instance(instance)], vec![effect])
            .await
    }

    /// The thread that sent a steer was told "steered" and moved on, so it hears
    /// when the run ended without confirming that it read the steer. Ids derive
    /// from the message, so a repeated reaction sends one notice
    /// (`notifyDroppedSteerSenders`, `Orchestrator.ts:19954-20003`).
    async fn tell_dropped_senders(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<(), DispatchError> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_message"]),
            turn_item_statuses: Some(vec!["cancelled"]),
            turn_item_run_ids: Some(vec![Some(run_id.clone())]),
            ..Default::default()
        };
        let items = self.read(thread_id, &[RecordField::TurnItems], filter);
        let dropped: Vec<MessageId> = (items.await?.turn_items.iter())
            .filter_map(|item| match item {
                TurnItem::UserMessage(item)
                    if matches!(
                        item.input_intent,
                        InputIntent::Steer | InputIntent::PromotedQueuedToSteer
                    ) =>
                {
                    Some(item.message_id.clone())
                }
                _ => None,
            })
            .collect();
        if dropped.is_empty() {
            return Ok(());
        }
        let filter = RecordFilter {
            message_ids: Some(dropped),
            ..Default::default()
        };
        let records = self
            .read(thread_id, &[RecordField::Messages], filter)
            .await?;
        for message in records.messages {
            let Some(sender) = value(&message.sender_thread_id).filter(|id| *id != thread_id)
            else {
                continue;
            };
            let reads = self.services().reads.get();
            let fields = &[];
            let shell = reads.thread_records(sender, fields, RecordFilter::default());
            let shell = match shell.await {
                Ok(records) => records.thread,
                Err(ReadError::NotFound(_)) => continue,
                Err(error) => return Err(projection(sender, error)),
            };
            if shell.archived_at.is_some() || shell.deleted_at.is_some() {
                continue;
            }
            let notice = dropped_notice(thread_id, &message, sender)?;
            let command = Command::from(ClientCommand::MessageDispatch(Box::new(notice)));
            let dispatcher = self.services().dispatcher.get();
            dispatcher.dispatch(command, Default::default()).await?;
        }
        Ok(())
    }

    /// An agent under load can fail to start before it takes the prompt; the restart
    /// still owes the turn (`retryContinuationStart`, `Orchestrator.ts:3959-3996`).
    async fn retry_continuation(&self, run: &Run) -> Result<bool, DispatchError> {
        let thread_id = &run.thread_id;
        let _lock = { self.services().dispatcher.get() }
            .lock_thread(thread_id)
            .await;
        let of_run = |types| RecordFilter {
            turn_item_types: Some(types),
            turn_item_run_ids: Some(vec![Some(run.id.clone())]),
            ..Default::default()
        };
        let stops = of_run(vec!["run_interrupt_request"]);
        let stops = self
            .read(thread_id, &[RecordField::TurnItems], stops)
            .await?;
        let stopped = |item: &TurnItem| item.status() != TurnItemStatus::Cancelled;
        if stops.turn_items.iter().any(stopped) {
            return Ok(false);
        }
        let fields = &[
            RecordField::Runs,
            RecordField::ProviderTurns,
            RecordField::TurnItems,
        ];
        let records = self.read(thread_id, fields, of_run(vec!["error"]));
        let records = records.await?;
        let Some(run) = records.runs.iter().find(|other| other.id == run.id) else {
            return Ok(false);
        };
        let Some(wait) = rules::continuation_start_retry(&records, run) else {
            return Ok(false);
        };
        let effect_of = |run_id: &RunId| format!("effect:restart-continuation:{run_id}");
        // This was no crash: the count of those stays as it is.
        let mut process_loss_count = None;
        if let Some(source) = rules::continued_run(run) {
            let previous = { self.services().reads.get() }
                .stored_effect(&effect_of(source))
                .await;
            let previous = previous.map_err(|error| projection(thread_id, error))?;
            if let Some(EffectRequest::RuntimeContinue {
                process_loss_count: count,
                ..
            }) = previous.map(|effect| effect.request)
            {
                process_loss_count = count;
            }
        }
        let command_id = format!("command:restart-continuation-retry:{}", run.id);
        let wait = i64::try_from(wait.as_millis()).unwrap_or(i64::MAX);
        let effect = PendingEffect {
            id: effect_of(&run.id),
            command_id: CommandId::new(command_id).expect("the id has a prefix"),
            thread_id: thread_id.clone(),
            request: EffectRequest::RuntimeContinue {
                source_run_id: run.id.clone(),
                process_loss_count,
                cause: None,
            },
            available_at: Timestamp::from_epoch_millis(
                self.now().epoch_millis().saturating_add(wait),
            ),
        };
        self.write(thread_id, Vec::new(), vec![effect]).await?;
        Ok(true)
    }

    /// A continuation loads its conversation before its turn starts, and the
    /// agent can keep work going for that turn. This stops it once the run is
    /// over with no other try to come (`endRestartLoad`,
    /// `Orchestrator.ts:4003-4031`).
    async fn end_restart_load(&self, run: &Run, source: &RunId) -> Result<(), DispatchError> {
        let Some(sessions) = self.services().sessions.get() else {
            return Ok(());
        };
        let fields = &[RecordField::ProviderThreads];
        let records = self
            .read(&run.thread_id, fields, RecordFilter::default())
            .await?;
        let mut threads = records.provider_threads.iter();
        let thread = threads.find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref());
        let Some(thread) = thread else {
            return Ok(());
        };
        let Some(session) = &thread.provider_session_id else {
            return Ok(());
        };
        if let Some(session) = sessions.get(session).await {
            // A try that ended before its start left the load with the run it
            // was to go on with.
            session.retry_restart_load(thread, source, &run.id);
            session.end_restart_load(thread, &run.id).await;
        }
        Ok(())
    }

    async fn end_stopped_load(&self, thread: &ThreadId, run: &RunId) -> Result<(), DispatchError> {
        let filter = RecordFilter {
            run_ids: Some(vec![run.clone()]),
            ..RecordFilter::default()
        };
        let records = self.read(thread, &[RecordField::Runs], filter).await?;
        let ended = { records.runs.iter() }.find(|it| {
            it.id == *run && matches!(it.status, RunStatus::Failed | RunStatus::Interrupted)
        });
        match ended.and_then(|run| Some((run, rules::continued_run(run)?))) {
            Some((run, source)) => self.end_restart_load(run, source).await,
            None => Ok(()),
        }
    }

    /// A hold waits for a person to look at what they queued. Nobody looks at
    /// messages from agents, the server or schedules, so a later run that
    /// completes releases those, unless it was stopped
    /// (`releaseUnattendedHolds`, `Orchestrator.ts:4035-4078`).
    async fn release_unattended_holds(
        &self,
        lock: &ThreadGuard,
        completed: &RunId,
    ) -> Result<(), DispatchError> {
        let thread_id = lock.thread_id();
        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Queued]),
            ..Default::default()
        };
        let queued = self.read(thread_id, &[RecordField::Runs], filter).await?;
        let mut held: Vec<Run> = queued.runs.into_iter().filter(is_held).collect();
        if held.is_empty() {
            return Ok(());
        }
        held.sort_by_key(|run| run.ordinal);
        let filter = RecordFilter {
            message_ids: Some(held.iter().map(|run| run.user_message_id.clone()).collect()),
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_statuses: Some(vec!["completed"]),
            turn_item_run_ids: Some(vec![Some(completed.clone())]),
            ..Default::default()
        };
        let fields = &[
            RecordField::Runs,
            RecordField::Messages,
            RecordField::TurnItems,
        ];
        let records = self.read(thread_id, fields, filter).await?;
        // Only the newest run completing shows that the thread moved past the
        // hold, not a late update of an older one.
        let latest = rules::latest_executed_run(&records.runs);
        if latest.is_none_or(|latest| latest.id != *completed)
            || !records.turn_items.is_empty()
            || rules::worktree_setup_pending(&records.thread, &records.runs)
        {
            return Ok(());
        }
        held.retain(|run| {
            records.messages.iter().any(|message| {
                message.id == run.user_message_id
                    && (message.created_by != Actor::User
                        || value(&message.scheduled_task_id).is_some())
            })
        });
        if held.is_empty() {
            return Ok(());
        }
        let now = self.now();
        let events = held.into_iter().map(|mut run| {
            run.queue_held = Some(Some(false));
            run_updated(run, now)
        });
        self.write(thread_id, events.collect(), Vec::new()).await
    }
}
