//! `dispatchMessage` up to the point where a message starts a run or waits:
//! reading, guards, what a message changes about its thread, how it joins
//! active work (`Orchestrator.ts:8550-9537`).

use std::sync::Arc;

use talia_contracts::{
    GuestMessageId, OrchestrationMessageContext, OrchestrationV2Actor as Actor,
    OrchestrationV2AppThreadSettledOverride as SettledOverride,
    OrchestrationV2AppThreadTitleRegeneration as TitleRegeneration,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDeliveryIntent as DeliveryIntent,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeQueueAfterActive as QueueAfterActive,
    OrchestrationV2CommandMessageDispatchDispatchModeStartImmediately as StartImmediately,
    OrchestrationV2CommandMessageDispatchDispatchModeSteerActive as SteerActive,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2ConversationMessageDelegatedCompletion as MessageWake,
    OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2IdleCompaction as IdleCompaction, OrchestrationV2Notification as Notification,
    OrchestrationV2NotificationSource as NotificationSource,
    OrchestrationV2ProviderGoalStatus as GoalStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2SubagentCompletionWake as CompletionWake,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy, TrimmedNonEmptyString,
};
use talia_kernel::{
    Decide, DispatchError, EffectRequest, ReadError, RecentRuns, RecordFilter, SettledSubagents,
    TitleKind, cause,
};
use talia_model::*;
use talia_provider::ProviderAdapter;
use talia_rules as rules;
use talia_rules::GoalCommand;

use crate::records::sent_message;
use crate::refuse::{failed, projection, unbuilt, value};
use crate::steer::Steer;
use crate::{Services, ask, goals, guards, limit, output, queue, start, steer};

/// Queued agent messages older than this keep other agents from steering past
/// them (`QUEUED_TURN_STEER_WINDOW_MS`).
const STEER_WINDOW_MS: i64 = 5 * 60_000;

/// One `message.dispatch` being decided.
pub(crate) struct Send<'a, 'd> {
    pub services: &'a Services,
    pub cx: &'a mut Decide<'d>,
    pub command: &'a Command,
    pub message: &'a MessageCommand,
    /// What `dispatchMessage` calls `projection`.
    pub records: ThreadRecords,
    /// The thread is created by this very command and has no stored rows.
    pub created_here: bool,
    /// The delegated tasks whose results this message brings.
    pub wake: Option<MessageWake>,
}

/// How the message is delivered once every rule has been applied.
pub(crate) struct Delivery {
    pub selection: ModelSelection,
    pub follows_thread_selection: bool,
    /// The task whose work this message continues.
    pub continued_task: Option<NodeId>,
    pub ahead: Ahead,
}

/// What a queued message does besides waiting its turn.
#[derive(Default)]
pub(crate) struct Ahead {
    /// It goes first, and this run is stopped for it.
    pub stop: Option<Stop>,
    /// It joins this run's turn once that runs.
    pub steer_when_ready: Option<RunId>,
}

pub(crate) struct Stop {
    pub run_id: RunId,
    pub reason: &'static str,
    /// The message replaces the stopped turn, so an older hold does not hold it.
    pub skips_held_queue: bool,
}

pub(crate) async fn run(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    sent: &MessageCommand,
) -> Result<(), DispatchError> {
    let created_here = cx.plan.events.iter().any(|event| {
        matches!(&event.body, EventBody::ThreadCreated(thread) if thread.id == sent.thread_id)
    });
    // `thread.create` sends its first message past the guards of the command.
    let thread = match created_here {
        true => None,
        false => Some(guards::thread_takes_messages(cx, command).await?),
    };
    refuse_what_is_not_built(cx, command, sent)?;
    let mut message = sent.clone();
    // Only an accepted guest message names its guest; a client cannot claim one.
    if let Some(Some(context)) = &mut message.context
        && value(&context.guest).is_some()
    {
        context.guest = None;
    }
    if let (Some(guest), Some(thread)) = (value(&sent.guest_message_id), &thread) {
        send_for_guest(cx, command, guest, thread, &mut message)?;
    }
    guards::within_turn_input_limit(cx, command, &message.text)?;
    let records = load(cx, &message, created_here).await?;
    // A client hides a message that tries a run again, so only a run of this thread counts. The
    // read has every run that did not complete.
    let retried = value(&message.retry_of_run_id);
    if !retried.is_some_and(|id| records.runs.iter().any(|run| run.id == *id)) {
        message.retry_of_run_id = None;
    }
    let send = Send {
        services,
        cx: &mut *cx,
        command,
        message: &message,
        records,
        created_here,
        wake: None,
    };
    send.dispatch().await?;
    match thread {
        Some(thread) => match services.delegation.get() {
            Some(delegation) => delegation.message_sent(cx, command, &message).await,
            None => guards::refuse_subagent_follow_up(cx, command, &message, &thread).await,
        },
        None => Ok(()),
    }
}

/// The owner sends a guest's message on: the words are the guest's, whatever
/// the client wrote (`emitGuestMessageSent`). The share changes first, so the
/// rest of the decision, which reads pending events, keeps the updated share.
fn send_for_guest(
    cx: &mut Decide<'_>,
    command: &Command,
    guest: &GuestMessageId,
    thread: &Thread,
    message: &mut MessageCommand,
) -> Result<(), DispatchError> {
    let now = cx.now();
    let sent = rules::decide_guest_message_send(thread, guest, now);
    let sent = sent.map_err(|why| failed(cx, command, why))?;
    cx.emit(
        EventDraft::new(
            thread.id.clone(),
            now,
            EventBody::ThreadGuestShareUpdated(Box::new(sent.thread)),
        )
        .instance(thread.provider_instance_id.clone()),
    );
    message.text = sent.text;
    message.context = Some(Some(OrchestrationMessageContext {
        version: Default::default(),
        guest: Some(Some(sent.guest)),
        records: Default::default(),
    }));
    Ok(())
}

/// `isLaunchCompletion`, of the command: the server says that a thread this one
/// launched has ended.
fn tells_of_a_launch(message: &MessageCommand) -> bool {
    message.creation_source == CreationSource::Server
        && matches!(
            value(&message.notification),
            Some(notice) if matches!(
                &notice.source,
                NotificationSource::System(source)
                    if matches!(source.launched_thread_id, Some(Some(_)))
            )
        )
}

/// The server says that work a goal can go on with is done: a command the agent
/// left behind, or news of a watched pull request (`goalNotice`).
fn tells_a_goal(message: &MessageCommand) -> bool {
    message.creation_source == CreationSource::Server
        && value(&message.notification).is_some_and(|notice| match &notice.source {
            NotificationSource::BackgroundCommand(_) => true,
            NotificationSource::Monitor(source) => value(&source.pull_request).is_some(),
            _ => false,
        })
}

/// Messages of other features. Each needs more than this crate does.
fn refuse_what_is_not_built(
    cx: &Decide<'_>,
    command: &Command,
    message: &MessageCommand,
) -> Result<(), DispatchError> {
    match value(&message.source_plan_ref) {
        Some(_) => Err(unbuilt(cx, command, "Implementing a plan")),
        None => Ok(()),
    }
}

/// `readCommandProjection` with `holdRunAwaitingCapture`, and this plan's
/// events on top.
async fn load(
    cx: &Decide<'_>,
    message: &MessageCommand,
    created_here: bool,
) -> Result<ThreadRecords, DispatchError> {
    let target = match &message.dispatch_mode {
        DispatchMode::SteerActive(steer) => Some(&steer.target_run_id),
        DispatchMode::RestartActive(restart) => Some(&restart.target_run_id),
        _ => None,
    };
    let keep = [
        value(&message.manual_continuation_of_run_id),
        value(&message.restart_continuation_of_run_id),
        value(&message.usage_limit_continuation_of_run_id),
        value(&message.steer_follow_up_of_run_id),
        value(&message.delegated_completion).map(|wake| &wake.parent_run_id),
        target,
    ];
    let recent = value(&message.idle_compaction)
        .is_none()
        .then(|| RecentRuns {
            keep_run_ids: keep.into_iter().flatten().cloned().collect(),
            keep_message_id: Some(message.message_id.clone()),
            omit_older_completed_runs: true,
            for_dispatch: true,
        });
    load_runs(cx, &message.thread_id, recent, created_here).await
}

pub(crate) async fn load_runs(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    recent: Option<RecentRuns>,
    created_here: bool,
) -> Result<ThreadRecords, DispatchError> {
    const FIELDS: &[RecordField] = &[
        RecordField::Runs,
        RecordField::Attempts,
        RecordField::Nodes,
        RecordField::Subagents,
        RecordField::ProviderSessions,
        RecordField::ProviderThreads,
        RecordField::ProviderTurns,
        RecordField::RuntimeRequests,
        RecordField::Messages,
        RecordField::TurnItems,
        RecordField::CheckpointScopes,
        RecordField::ContextTransfers,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(vec!["user_message", "error"]),
        message_roles: Some(vec!["user"]),
        omit_settled_leaf_nodes: true,
        omit_settled_subagents: SettledSubagents::Omit,
        omit_settled_subagent_records: true,
        context_transfer_statuses: Some(vec!["pending"]),
        recent_command_runs: recent,
        ..Default::default()
    };
    let mut records = cx.records_with_pending(thread_id, FIELDS, filter).await?;
    if created_here {
        return Ok(records);
    }
    // The latest run counts as waiting until its turn-end capture commits: the
    // next turn must line up behind it.
    if let Some(latest) = rules::latest_started_run(&records.runs)
        && latest.status == RunStatus::Completed
        && latest.checkpoint_id.is_none()
    {
        let id = latest.id.clone();
        let capture = format!("effect:checkpoint.capture:{id}");
        let unsettled = match cx.reads.effect_is_unsettled(&capture).await {
            Ok(unsettled) => unsettled,
            // Upstream goes on without the answer.
            Err(ReadError::Failed { .. }) => false,
            Err(error) => return Err(projection(thread_id, error)),
        };
        for run in records
            .runs
            .iter_mut()
            .filter(|run| unsettled && run.id == id)
        {
            run.status = RunStatus::Waiting;
            run.completed_at = None;
        }
    }
    Ok(records)
}

/// `notificationTasks`. A command's own read leaves out tasks that are done.
pub(crate) async fn wake_tasks(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    wake: Option<&MessageWake>,
) -> Result<Vec<Subagent>, DispatchError> {
    let Some(wake) = wake else {
        return Ok(Vec::new());
    };
    let filter = RecordFilter {
        subagent_run_ids: Some(vec![wake.parent_run_id.clone()]),
        ..Default::default()
    };
    let found = cx
        .reads
        .thread_records(thread_id, &[RecordField::Subagents], filter);
    let found = found.await.map_err(|error| projection(thread_id, error))?;
    Ok(found.subagents)
}

/// The run a mode joins, for the two that join one.
fn joined_run(mode: &DispatchMode) -> Option<&RunId> {
    match mode {
        DispatchMode::SteerActive(steer) => Some(&steer.target_run_id),
        DispatchMode::RestartActive(restart) => Some(&restart.target_run_id),
        _ => None,
    }
}

fn queue_after_active() -> DispatchMode {
    let r#type = Default::default();
    DispatchMode::QueueAfterActive(QueueAfterActive { r#type })
}

fn start_immediately() -> DispatchMode {
    let r#type = Default::default();
    DispatchMode::StartImmediately(StartImmediately { r#type })
}

impl Send<'_, '_> {
    pub fn fail(&self, why: impl Into<String>) -> DispatchError {
        failed(self.cx, self.command, why.into())
    }

    pub fn unbuilt(&self, what: &str) -> DispatchError {
        unbuilt(self.cx, self.command, what)
    }

    /// `OrchestratorProviderAdapterError`
    pub fn adapter_error(
        &self,
        instance: &ProviderInstanceId,
        error: impl Into<Box<dyn std::error::Error + std::marker::Send + Sync>>,
    ) -> DispatchError {
        DispatchError::Adapter {
            command_id: self.command.command_id().clone(),
            provider_instance_id: instance.clone(),
            cause: Some(cause(error)),
        }
    }

    pub async fn compactions(&self) -> Result<Vec<TurnItem>, DispatchError> {
        ask::compactions(self.cx, &self.records).await
    }

    pub fn is_fresh(&self) -> bool {
        self.message.fresh_context == Some(Some(true))
    }

    async fn dispatch(mut self) -> Result<(), DispatchError> {
        if self.is_stale_follow_up().await?
            || self.is_stale_continuation().await?
            || self.is_stale_question().await?
        {
            let now = self.cx.now();
            let thread = self.records.thread.clone();
            let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
            let thread_id = self.message.thread_id.clone();
            self.cx.emit(EventDraft::new(thread_id, now, body));
            return Ok(());
        }
        self.reload_for_another_model().await?;
        if let Some(run_id) = value(&self.message.manual_continuation_of_run_id) {
            self.can_resume(run_id)?;
        }
        if let Some(run_id) = value(&self.message.usage_limit_continuation_of_run_id)
            && let Some(thread) =
                limit::refused_continuation(&self.records, self.message, run_id, self.cx.now())
        {
            let now = self.cx.now();
            let thread_id = self.message.thread_id.clone();
            let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
            self.cx.emit(EventDraft::new(thread_id, now, body));
            return Ok(());
        }
        // The worker looked at an earlier state. What committed since (a
        // snooze, a changed model, an expired cache, a new run or a delegated
        // result) drops the `/compact` instead of being undone by it.
        if value(&self.message.idle_compaction) == Some(&IdleCompaction::BeforeCacheExpires)
            && !self.may_still_compact()
        {
            let now = self.cx.now();
            let thread = self.records.thread.clone();
            let thread_id = self.message.thread_id.clone();
            let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
            self.cx.emit(EventDraft::new(thread_id, now, body));
            return Ok(());
        }
        let (thread, id) = (&self.records.thread, &self.message.thread_id);
        if thread.deleted_at.is_some() {
            return Err(self.fail(format!("Thread {id} is deleted.")));
        }
        if thread.archived_at.is_some() {
            return Err(self.fail(format!("Thread {id} is archived.")));
        }
        if let Some(problem) = output::request_problem(self.message) {
            return Err(self.fail(problem));
        }
        self.mark_first_visit();
        let own = value(&self.message.sender_thread_id) == Some(id);
        // A message the agent never read still belongs to the run it was sent into.
        // A wake belongs to the task that delegated, which its own message says.
        let is_wake = value(&self.message.delegated_completion).is_some();
        let source = value(&self.message.restart_continuation_of_run_id)
            .or_else(|| value(&self.message.steer_follow_up_of_run_id).filter(|_| !is_wake));
        let continued_task = { self.records.runs.iter() }
            .find(|run| match source {
                Some(source) => run.id == *source,
                None => own && rules::is_active_run(run),
            })
            .and_then(|run| value(&run.delegated_task_id).cloned());
        self.wake_thread();
        self.set_title().await?;

        let selection = value(&self.message.model_selection);
        let selection = selection.unwrap_or(&self.records.thread.model_selection);
        let selection = selection.clone();
        let mut ahead = Ahead::default();
        let mut mode = self.resolve_mode(&selection, &mut ahead).await?;
        let continues = value(&self.message.restart_continuation_of_run_id).is_some();
        if self.notification().is_some()
            && !(self.message.created_by == Actor::Agent
                && matches!(
                    self.message.creation_source,
                    CreationSource::Server | CreationSource::Provider
                )
                && match mode {
                    DispatchMode::QueueAfterActive(_) => true,
                    DispatchMode::StartImmediately(_) => continues,
                    _ => false,
                })
        {
            return Err(
                self.fail("Notifications must be server- or provider-created queued messages.")
            );
        }
        self.wake = self.owed_wake(&mode)?;
        if let Some(run_id) = self.wake_joins().await? {
            mode = DispatchMode::SteerActive(SteerActive {
                r#type: Default::default(),
                target_run_id: run_id,
            });
        }
        let Some(target_run_id) = joined_run(&mode) else {
            return self.deliver(mode, selection, continued_task, ahead).await;
        };
        self.goal_is_supported(&selection.instance_id).await?;
        let text = self.text();
        let message = Message {
            text,
            notification: self.notification().cloned().map(Some),
            delegated_completion: self.wake.clone().map(Some),
            ..sent_message(self.message, self.cx.env.now())
        };
        // Results of the server's own work join on the model that runs.
        let from_server = self.wake.is_some() || self.notification().is_some();
        let selection = match self.run(target_run_id) {
            Some(run) if from_server => run.model_selection.clone(),
            _ => selection,
        };
        let steer = Steer {
            services: self.services,
            cx: self.cx,
            command: self.command,
            records: &self.records,
            selection: &selection,
            target_run_id,
            message,
            promoted: false,
            force_restart: matches!(mode, DispatchMode::RestartActive(_)),
        };
        steer.dispatch().await
    }

    /// Whether the thread is still idle and its cache warm, for the server's
    /// own `/compact`.
    fn may_still_compact(&self) -> bool {
        let records = &self.records;
        let now = self.cx.env.now().epoch_millis();
        let busy = records.runs.iter().any(|run| {
            let waits_for_result = value(&run.delegated_completion).is_some_and(|owed| {
                owed.disposition == Disposition::Open
                    && owed.delivery.as_ref().is_some_and(|delivery| {
                        !{ records.messages.iter() }.any(|sent| sent.id == delivery.message_id)
                    })
            });
            run.status == RunStatus::Queued || rules::is_active_run(run) || waits_for_result
        });
        !busy && rules::idle_compaction_window(records, now).is_some()
    }

    /// The wake this message brings, which must still be the one that is out.
    fn owed_wake(&self, mode: &DispatchMode) -> Result<Option<MessageWake>, DispatchError> {
        let message = self.message;
        let Some(sent) = value(&message.delegated_completion) else {
            return Ok(None);
        };
        if message.created_by != Actor::Agent
            || message.creation_source != CreationSource::Server
            || !matches!(mode, DispatchMode::QueueAfterActive(_))
        {
            return Err(
                self.fail("Delegated completion delivery must be a server-created queued message.")
            );
        }
        let owed = self.run(&sent.parent_run_id);
        let owed = owed.and_then(|run| value(&run.delegated_completion));
        let is_open = |owed: &&Cohort| owed.disposition == Disposition::Open;
        let delivery = owed.filter(is_open).and_then(|owed| owed.delivery.as_ref());
        let is_sent = { self.records.messages.iter() }.any(|sent| sent.id == message.message_id)
            && value(&message.steer_follow_up_of_run_id).is_none()
            && !rules::is_undelivered_mailbox_steer(&self.records, &message.message_id);
        let delivery = delivery.filter(|delivery| {
            delivery.generation == sent.generation
                && delivery.message_id == message.message_id
                && !is_sent
        });
        let Some(delivery) = delivery else {
            return Err(self.fail("Delegated completion delivery is no longer dispatchable."));
        };
        Ok(Some(MessageWake {
            parent_run_id: sent.parent_run_id.clone(),
            generation: delivery.generation,
            task_ids: delivery.task_ids.clone(),
        }))
    }

    /// The running turn that hears of tasks which were to wake their parent at
    /// any time, of a task's notice or a launched thread's, or of work its goal
    /// goes on with, when its agent takes messages in between.
    async fn wake_joins(&self) -> Result<Option<RunId>, DispatchError> {
        let (records, message) = (&self.records, self.message);
        let of_a_task = matches!(
            self.notification().map(|notice| &notice.source),
            Some(NotificationSource::DelegatedTask(_))
        );
        let launch = tells_of_a_launch(message);
        let for_a_goal = tells_a_goal(message);
        if self.wake.is_none() && !of_a_task && !launch && !for_a_goal {
            return Ok(None);
        }
        let wakes_always = |id: &NodeId| {
            let task = records.subagents.iter().find(|task| task.id == *id);
            task.is_some_and(|task| value(&task.completion_wake) == Some(&CompletionWake::Always))
        };
        // Its turn turned a message down that comes again: joining it loses it.
        // Steering refuses a command, so what reads like one stays queued.
        if self.is_fresh()
            || value(&message.steer_follow_up_of_run_id).is_some()
            || rules::is_slash_command(&message.text, &message.attachments)
            || (self.wake.iter()).any(|wake| !wake.task_ids.iter().all(wakes_always))
        {
            return Ok(None);
        }
        let mut runs = records.runs.iter();
        let Some(active) = runs.find(|run| run.status == RunStatus::Running) else {
            return Ok(None);
        };
        let conversation = { records.provider_threads.iter() }
            .find(|thread| Some(&thread.id) == active.provider_thread_id.as_ref());
        let pursues = conversation
            .and_then(|thread| thread.goal.as_ref())
            .is_some_and(|goal| goal.status == GoalStatus::Active);
        let session = conversation.and_then(|thread| thread.provider_session_id.as_ref());
        let has_turn = records.provider_turns.iter().any(|turn| {
            turn.run_attempt_id == active.active_attempt_id && turn.status == TurnStatus::Running
        });
        let (Some(session), Some(sessions)) = (session, self.services.sessions.get()) else {
            return Ok(None);
        };
        if !has_turn || self.is_maintenance(active) || (for_a_goal && !pursues) {
            return Ok(None);
        }
        let Some(session) = sessions.get(session).await else {
            return Ok(None);
        };
        // Only a steer receipt proves the model read a launch notice.
        let unread = launch
            && (!session.features().reports_steer_acceptance
                || !rules::unattended_steer_allowed(
                    records,
                    &active.id,
                    &active.model_selection,
                    !message.attachments.is_empty(),
                ));
        let turns = &session.provider_session().capabilities.turns;
        let joins = !unread
            && turns.supports_active_steering
            && turns.active_steering_interrupts_tools != Some(Some(true))
            && !self.stop_reached(&active.id).await?;
        Ok(joins.then(|| active.id.clone()))
    }

    /// Every task of the run a wake is for: its notice counts them all.
    pub async fn wake_tasks(&self) -> Result<Vec<Subagent>, DispatchError> {
        wake_tasks(self.cx, self.command.thread_id(), self.wake.as_ref()).await
    }

    /// The text to store: a wake says how its tasks stand now.
    pub fn text(&self) -> String {
        match &self.wake {
            Some(wake) => {
                rules::delegated_completion_wake_detail(&wake.task_ids, &self.records.subagents)
            }
            None => self.message.text.clone(),
        }
    }

    /// Whether this is a message the agent did not read in its turn, and there
    /// is nothing left to send again: Stop dropped it, or it moved on.
    async fn is_stale_follow_up(&self) -> Result<bool, DispatchError> {
        let message = self.message;
        let Some(source) = value(&message.steer_follow_up_of_run_id) else {
            return Ok(false);
        };
        let thread = &self.records.thread;
        let sent_there = { self.records.messages.iter() }
            .any(|sent| sent.id == message.message_id && sent.run_id.as_ref() == Some(source));
        // A launch notice the agent did not read comes again after Stop too.
        Ok(self.run(source).is_none()
            || (!tells_of_a_launch(message) && self.stop_reached(source).await?)
            || !matches!(message.dispatch_mode, DispatchMode::QueueAfterActive(_))
            || !sent_there
            || thread.archived_at.is_some()
            || thread.deleted_at.is_some())
    }

    /// Whether the server is not to go on with the run any more: something ran
    /// since, the user put the thread away or changed its agent, or Stop reached
    /// the run.
    async fn is_stale_continuation(&self) -> Result<bool, DispatchError> {
        let Some(source) = value(&self.message.restart_continuation_of_run_id) else {
            return Ok(false);
        };
        let filter = RecordFilter {
            turn_item_types: Some(vec!["secret_request"]),
            turn_item_run_id: Some(source.clone()),
            ..Default::default()
        };
        let secrets = self.read(&[RecordField::TurnItems], filter).await?;
        let records = ThreadRecords {
            turn_items: secrets.turn_items,
            ..self.records.clone()
        };
        let refused = rules::restart_refusal(&records, source, self.cx.now());
        Ok(refused.is_some() || self.stop_reached(source).await?)
    }

    /// Whether this tells of a question that nobody has any more.
    async fn is_stale_question(&self) -> Result<bool, DispatchError> {
        let Some(task_ids) = rules::question_wake_tasks(self.notification()) else {
            return Ok(false);
        };
        let of_wake = |task: &&Subagent| task_ids.contains(&task.id);
        let known = self.records.subagents.iter().find(of_wake).cloned();
        let task = match known {
            Some(task) => Some(task),
            None => {
                let filter = RecordFilter {
                    subagent_ids: Some(task_ids.to_vec()),
                    ..Default::default()
                };
                let read = self.read(&[RecordField::Subagents], filter).await?;
                read.subagents.into_iter().next()
            }
        };
        let Some(task) = task else {
            return Ok(false);
        };
        let asked = match &task.child_thread_id {
            Some(child) if !rules::is_settled_task(&task) => {
                let fields = &[RecordField::RuntimeRequests];
                let read = self.cx.records(child, fields, RecordFilter::default());
                read.await?.runtime_requests
            }
            _ => Vec::new(),
        };
        let (thread_id, message_id) = (&self.message.thread_id, &self.message.message_id);
        Ok(rules::is_stale_question_wake(
            thread_id, message_id, &task, &asked,
        ))
    }

    /// A provider switch can reach back to any delivery on the old thread, so
    /// it reads every run.
    async fn reload_for_another_model(&mut self) -> Result<(), DispatchError> {
        if value(&self.message.idle_compaction).is_some() {
            return Ok(());
        }
        let records = &self.records;
        let chosen = value(&self.message.model_selection);
        let destination = chosen.unwrap_or(&records.thread.model_selection);
        let queued = chosen.unwrap_or_else(|| rules::queue_tail_model_selection(records));
        let transfers = records.context_transfers.iter().any(|transfer| {
            matches!(
                transfer.r#type,
                TransferType::Fork | TransferType::MergeBack
            )
        });
        let leaves_provider = [
            self.current_provider_thread(),
            active_provider_thread(records),
        ]
        .into_iter()
        .flatten()
        .any(|thread| {
            thread.provider_instance_id != destination.instance_id
                || thread.provider_instance_id != queued.instance_id
        });
        let active_on_another_model = records.runs.iter().any(|run| {
            rules::is_active_run(run)
                && self.notification().is_none()
                && value(&self.message.delegated_completion).is_none()
                && !rules::model_selections_equal(&run.model_selection, destination)
        });
        if transfers || leaves_provider || active_on_another_model {
            let thread_id = &self.message.thread_id;
            self.records = load_runs(self.cx, thread_id, None, self.created_here).await?;
        }
        Ok(())
    }

    /// What the agent goes on for by itself, with output its session holds.
    pub fn notification(&self) -> Option<&Notification> {
        value(&self.message.notification)
    }

    /// `dispatchProviderThread` for a message: a fresh start and a notification
    /// act on the active session, a wake on the conversation that delegated, any other continues
    /// the conversation.
    pub fn current_provider_thread(&self) -> Option<&ProviderThread> {
        let records = &self.records;
        if self.is_fresh() || self.notification().is_some() {
            return active_provider_thread(records);
        }
        let parent = value(&self.message.delegated_completion);
        let parent = parent.and_then(|wake| self.run(&wake.parent_run_id));
        let thread = parent.and_then(|run| {
            let mut threads = records.provider_threads.iter();
            threads.find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())
        });
        let boundary = rules::context_boundary_ordinal(records);
        thread
            .filter(|thread| !rules::provider_thread_predates_boundary(thread, boundary))
            .or_else(|| rules::conversation_provider_thread(records))
    }

    /// Resume is offered for a run that was interrupted, hit its usage limit or
    /// lost its folder, while nothing ran after it.
    fn can_resume(&self, run_id: &RunId) -> Result<(), DispatchError> {
        let records = &self.records;
        let source = records.runs.iter().find(|run| &run.id == run_id);
        let resumable = source.is_some_and(|run| {
            let failure = rules::latest_root_provider_failure(Some(run), &records.turn_items);
            run.status == RunStatus::Interrupted
                || failure.is_some_and(|failure| {
                    failure.class
                        == talia_contracts::OrchestrationV2ProviderFailureClass::UsageLimit
                        || { failure.code.as_ref() }
                            .is_some_and(|code| code.as_str() == "t3_workspace_missing")
                })
        });
        let latest = rules::latest_executed_run(&records.runs).map(|run| &run.id);
        let waits = records.runtime_requests.iter().any(|request| {
            request.status == talia_contracts::OrchestrationV2RuntimeRequestStatus::Pending
        });
        let starts = matches!(
            self.message.dispatch_mode,
            DispatchMode::StartImmediately(_)
        );
        if starts
            && resumable
            && latest == Some(run_id)
            && records.thread.archived_at.is_none()
            && records.thread.deleted_at.is_none()
            && !waits
        {
            return Ok(());
        }
        Err(self.fail("This thread can no longer be resumed from that run."))
    }

    /// Adds a thread event and makes its thread the current one.
    fn update_thread(&mut self, now: Timestamp, body: fn(Box<Thread>) -> EventBody, new: Thread) {
        let instance = new.provider_instance_id.clone();
        let event = EventDraft::new(new.id.clone(), now, body(Box::new(new.clone())));
        self.cx.emit(event.instance(instance));
        self.records.thread = new;
    }

    /// Imported history without a visit stays read. The first new message sets
    /// the mark, a millisecond back so that a run that ends at once is unread.
    fn mark_first_visit(&mut self) {
        let MessageCommand {
            text, attachments, ..
        } = self.message;
        if self.records.thread.last_visited_at.is_some()
            || rules::is_native_maintenance_command(text, attachments)
        {
            return;
        }
        let now = self.cx.now();
        let mut thread = self.records.thread.clone();
        thread.last_visited_at = Timestamp::from_epoch_millis(now.epoch_millis() - 1);
        self.update_thread(now, EventBody::ThreadMetadataUpdated, thread);
    }

    /// Any message takes a settled thread back into work. Only one that someone
    /// sent ends a snooze.
    fn wake_thread(&mut self) {
        if let Some(settled) = self.records.thread.settled_override {
            let now = self.cx.now();
            let mut thread = self.records.thread.clone();
            thread.settled_override = None;
            thread.settled_at = None;
            thread.unsettled_at = Some(match settled {
                SettledOverride::Active => value(&thread.unsettled_at).copied(),
                SettledOverride::Settled => Some(now),
            });
            thread.updated_at = now;
            self.update_thread(now, EventBody::ThreadUnsettled, thread);
        }
        if value(&self.records.thread.snoozed_until).is_some()
            && value(&self.message.scheduled_task_id).is_none()
            && self.notification().is_none()
            && value(&self.message.delegated_completion).is_none()
        {
            let now = self.cx.now();
            let mut thread = self.records.thread.clone();
            thread.snoozed_until = Some(None);
            thread.snoozed_at = Some(None);
            thread.updated_at = now;
            self.update_thread(now, EventBody::ThreadUnsnoozed, thread);
        }
    }

    /// The first real message names a thread nobody named.
    async fn set_title(&mut self) -> Result<(), DispatchError> {
        let MessageCommand {
            text, attachments, ..
        } = self.message;
        let seed = value(&self.message.title_seed);
        let seeds = self.seeds_untitled_thread(seed).await?;
        if rules::is_native_maintenance_command(text, attachments)
            || !(seeds || self.only_maintenance_before().await?)
        {
            return Ok(());
        }
        let now = self.cx.now();
        let mut thread = self.records.thread.clone();
        if let Some(seed) = seed {
            thread.title = seed.clone();
        }
        thread.title_regeneration = Some(Some(TitleRegeneration {
            request_id: self.command.command_id().clone(),
            started_at: now,
        }));
        thread.updated_at = now;
        self.update_thread(now, EventBody::ThreadMetadataUpdated, thread);
        let message_id = self.message.message_id.clone();
        let kind = TitleKind::Initial { message_id };
        let request = EffectRequest::TitleGenerate { kind };
        self.cx
            .effect(self.command, "thread-title.generate", request);
        Ok(())
    }

    async fn seeds_untitled_thread(
        &self,
        seed: Option<&TrimmedNonEmptyString>,
    ) -> Result<bool, DispatchError> {
        let Some(seed) = seed else {
            return Ok(false);
        };
        if !self.created_here {
            let count = self.cx.reads.message_count(&self.message.thread_id).await;
            if count.map_err(|error| failed(self.cx, self.command, error))? > 0 {
                return Ok(false);
            }
        }
        let seed = Some(seed.as_str());
        Ok(!rules::has_title_set_before_first_message(
            &self.records.thread,
            seed,
        ))
    }

    /// Someone's first words after nothing but `/compact` and `/logout`.
    async fn only_maintenance_before(&self) -> Result<bool, DispatchError> {
        if self.message.created_by != Actor::User
            || self.records.thread.title_renamed == Some(Some(true))
        {
            return Ok(false);
        }
        let maintenance = |message: &Message| {
            rules::is_native_maintenance_command(&message.text, &message.attachments)
        };
        let loaded = &self.records.messages;
        let items = { self.records.turn_items.iter() }.all(|item| match item {
            TurnItem::UserMessage(item) => {
                rules::is_native_maintenance_command(&item.text, &item.attachments)
            }
            _ => true,
        });
        if !items || !loaded.iter().all(maintenance) {
            return Ok(false);
        }
        if self.created_here {
            return Ok(!loaded.is_empty());
        }
        let filter = RecordFilter {
            message_roles: Some(vec!["user"]),
            ..Default::default()
        };
        let stored = self.read(&[RecordField::Messages], filter).await?.messages;
        Ok(!(stored.is_empty() && loaded.is_empty()) && stored.iter().all(maintenance))
    }

    /// Stored records of this thread, failing as `mapDispatchError` does.
    pub async fn read(
        &self,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, DispatchError> {
        ask::read(self.cx, self.command, fields, filter).await
    }

    /// [`ask::adapter`], failing as `mapDispatchError` does.
    pub async fn dispatch_adapter(
        &self,
        instance: &ProviderInstanceId,
    ) -> Result<Arc<dyn ProviderAdapter>, DispatchError> {
        ask::dispatch_adapter(self.services, self.cx, self.command, instance).await
    }

    pub async fn capabilities(
        &self,
        adapter: &Arc<dyn ProviderAdapter>,
    ) -> Result<ProviderCapabilities, DispatchError> {
        let read = adapter.capabilities().await;
        read.map_err(|error| failed(self.cx, self.command, error))
    }

    async fn goal_is_supported(&self, instance: &ProviderInstanceId) -> Result<(), DispatchError> {
        let MessageCommand {
            text, attachments, ..
        } = self.message;
        goals::ensure_supported(
            self.services,
            self.cx,
            self.command,
            (text, attachments),
            instance,
        )
        .await
    }

    pub async fn stop_reached(&self, run_id: &RunId) -> Result<bool, DispatchError> {
        ask::stop_reached(self.cx, self.command, run_id).await
    }

    fn run(&self, run_id: &RunId) -> Option<&Run> {
        self.records.runs.iter().find(|run| &run.id == run_id)
    }

    /// The mode after every rule that turns a message away from the running
    /// turn.
    async fn resolve_mode(
        &self,
        selection: &ModelSelection,
        ahead: &mut Ahead,
    ) -> Result<DispatchMode, DispatchError> {
        let message = self.message;
        let intent = value(&message.delivery_intent).copied();
        let automatic = intent == Some(DeliveryIntent::Auto);
        let goal = goals::native(
            self.services,
            self.cx,
            self.command,
            (&message.text, &message.attachments),
            &selection.instance_id,
        )
        .await?;
        let requested = &message.dispatch_mode;
        // A goal command keeps the run it was sent at; it is queued below.
        let mut mode = if goal.is_some() {
            rules::resolve_message_dispatch_intent(&self.records, requested, intent)
        } else {
            rules::resolve_message_dispatch(
                &self.records,
                requested,
                intent,
                &message.text,
                &message.attachments,
            )
        };
        if self.joins_too_late(&mode) {
            mode = start_immediately();
        }
        if automatic
            && let Some(run_id) = joined_run(&mode)
            && self.stop_reached(run_id).await?
        {
            mode = queue_after_active();
        }
        if automatic
            && message.created_by == Actor::Agent
            && joined_run(&mode).is_some()
            && self.waits_behind_agents().await?
        {
            mode = queue_after_active();
        }
        if let DispatchMode::RestartActive(restart) = &mode
            && self.stop_reached(&restart.target_run_id).await?
        {
            mode = start_immediately();
        }
        // A scheduled send never disturbs the turn it would join.
        let unattended = automatic && value(&message.scheduled_task_id).is_some();
        if let Some(run_id) = joined_run(&mode)
            && ((unattended
                && !rules::unattended_steer_allowed(
                    &self.records,
                    run_id,
                    selection,
                    !message.attachments.is_empty(),
                ))
                // A result is asked of one whole turn.
                || self.is_fresh()
                || value(&message.output_schema).is_some())
        {
            mode = queue_after_active();
        }
        if let Some(goal) = goal {
            (mode, ahead.stop) = self.queue_goal(goal, mode, intent, unattended).await?;
        }
        if let DispatchMode::SteerActive(steer) = &mode
            && self.waits_for_switch(&steer.target_run_id).await?
        {
            mode = queue_after_active();
        }
        if let DispatchMode::RestartActive(restart) = &mode
            && self.restarts_as_next_turn(&restart.target_run_id).await?
        {
            ahead.stop = Some(Stop {
                run_id: restart.target_run_id.clone(),
                reason: "Stopped to send a new message",
                skips_held_queue: true,
            });
            mode = queue_after_active();
        }
        if let DispatchMode::SteerActive(steer) = &mode
            && self.is_not_ready(&steer.target_run_id).await?
        {
            // A caller that may not park its message waits for a turn of its own.
            if !steer::limit_forbids_parked(self.cx) {
                self.can_park(&steer.target_run_id).await?;
                ahead.steer_when_ready = Some(steer.target_run_id.clone());
            }
            mode = queue_after_active();
        }
        Ok(mode)
    }

    /// An agent that can stop a turn but not restart it with new input gets the
    /// message as its next turn: first in the queue, with the turn stopped.
    async fn restarts_as_next_turn(&self, run_id: &RunId) -> Result<bool, DispatchError> {
        let MessageCommand {
            text, attachments, ..
        } = self.message;
        let running = |run: &&Run| run.status == RunStatus::Running;
        let Some(target) = self.run(run_id).filter(running) else {
            return Ok(false);
        };
        let (threads, sessions) = (
            &self.records.provider_threads,
            &self.records.provider_sessions,
        );
        let turns = rules::provider_turn_capabilities(threads, sessions, target);
        Ok(turns.is_some_and(|turns| {
            turns.supports_interrupt
                && turns.supports_queued_messages
                && !turns.supports_steering_by_interrupt_restart
        }) && !rules::is_native_maintenance_command(text, attachments)
            && !self.is_maintenance(target)
            && !self.stop_reached(run_id).await?)
    }

    /// Whether the run signs out or compacts, which nothing may cut short.
    fn is_maintenance(&self, run: &Run) -> bool {
        { self.records.messages.iter() }
            .find(|message| message.id == run.user_message_id)
            .is_some_and(|m| rules::is_native_maintenance_command(&m.text, &m.attachments))
    }

    /// The run is active, but its agent has no turn yet that takes a message.
    async fn is_not_ready(&self, run_id: &RunId) -> Result<bool, DispatchError> {
        let Some(target) = self.run(run_id) else {
            return Ok(false);
        };
        let has_turn = self.records.provider_turns.iter().any(|turn| {
            turn.run_attempt_id == target.active_attempt_id && turn.status == TurnStatus::Running
        });
        let waits = match target.status {
            RunStatus::Preparing | RunStatus::Starting => true,
            RunStatus::Running => !has_turn,
            _ => false,
        };
        Ok(waits && !self.stop_reached(run_id).await?)
    }

    /// Refuses what could not join the turn later either.
    async fn can_park(&self, run_id: &RunId) -> Result<(), DispatchError> {
        let Some(target) = self.run(run_id) else {
            return Ok(());
        };
        let (services, instance) = (self.services, &target.provider_instance_id);
        steer::ensure_steers(services, self.cx, self.command, instance).await?;
        let MessageCommand {
            text, attachments, ..
        } = self.message;
        steer::can_steer(self.cx, self.command, text, attachments)
    }

    /// The client may show a running turn while its end is being stored.
    fn joins_too_late(&self, mode: &DispatchMode) -> bool {
        let restart = matches!(mode, DispatchMode::RestartActive(_));
        let Some(target) = joined_run(mode).and_then(|run_id| self.run(run_id)) else {
            return false;
        };
        let turns: Vec<ProviderTurn> = { self.records.provider_turns.iter() }
            .filter(|turn| Some(&turn.node_id) == target.root_node_id.as_ref())
            .cloned()
            .collect();
        let attempt = target.active_attempt_id.as_ref();
        let turn = rules::latest_provider_turn_for_attempt(&turns, attempt);
        target.status == RunStatus::Completed
            || (restart && !rules::is_active_run(target))
            || (matches!(target.status, RunStatus::Running | RunStatus::Waiting)
                && turn.is_some_and(|turn| {
                    turn.status == TurnStatus::Completed
                        || (restart
                            && !matches!(turn.status, TurnStatus::Pending | TurnStatus::Running))
                }))
    }

    /// An agent's automatic send must not overtake its own earlier message, nor
    /// any that has waited too long.
    async fn waits_behind_agents(&self) -> Result<bool, DispatchError> {
        let now = self.cx.now().epoch_millis();
        let pending: Vec<&Run> = { self.records.runs.iter() }
            .filter(|run| run.status == RunStatus::Queued && run.queue_held != Some(Some(true)))
            .collect();
        if pending.iter().any(|run| {
            value(&run.steer_when_ready_run_id).is_none()
                && now - run.requested_at.epoch_millis() >= STEER_WINDOW_MS
        }) {
            return Ok(true);
        }
        let ids: Vec<MessageId> = { pending.iter() }
            .filter(|run| value(&run.explicit_queue).is_none())
            .map(|run| run.user_message_id.clone())
            .collect();
        if ids.is_empty() {
            return Ok(false);
        }
        let filter = RecordFilter {
            message_ids: Some(ids),
            ..Default::default()
        };
        let queued = self.read(&[RecordField::Messages], filter).await?.messages;
        let linked = value(&self.message.linked_sender);
        Ok(queued.iter().any(|message| {
            let sender = value(&message.linked_sender);
            message.created_by == Actor::Agent
                && match (linked, sender) {
                    (Some(own), Some(theirs)) => {
                        own.environment_id == theirs.environment_id
                            && own.thread_id == theirs.thread_id
                    }
                    (None, None) => {
                        value(&message.sender_thread_id) == value(&self.message.sender_thread_id)
                    }
                    _ => false,
                }
        }))
    }

    /// A goal command never joins a running turn. One that starts or ends goal
    /// work stops the run and goes first; the rest wait.
    async fn queue_goal(
        &self,
        goal: GoalCommand,
        mode: DispatchMode,
        intent: Option<DeliveryIntent>,
        unattended: bool,
    ) -> Result<(DispatchMode, Option<Stop>), DispatchError> {
        let target = match (joined_run(&mode), &mode) {
            (Some(run_id), _) => self.run(run_id),
            (None, DispatchMode::QueueAfterActive(_)) if intent.is_some() => {
                { self.records.runs.iter() }.rfind(|run| rules::is_live_run(run))
            }
            _ => None,
        };
        let Some(target) = target else {
            return Ok((mode, None));
        };
        let records = &self.records;
        let status = rules::provider_thread_for_run(&records.provider_threads, target)
            .and_then(|thread| thread.goal.as_ref())
            .map(|goal| goal.status);
        let stops = !unattended
            && rules::is_live_run(target)
            && rules::goal_command_stops_active_run(&goal, status)
            && !self.is_maintenance(target)
            && !self.stop_reached(&target.id).await?;
        let stop = stops.then(|| Stop {
            run_id: target.id.clone(),
            reason: "Stopped to apply /goal",
            skips_held_queue: false,
        });
        Ok((queue_after_active(), stop))
    }

    /// A steer to another provider waits when the running one cannot restart
    /// its turn for new input.
    async fn waits_for_switch(&self, run_id: &RunId) -> Result<bool, DispatchError> {
        let chosen = value(&self.message.model_selection);
        let (Some(chosen), Some(target)) = (chosen, self.run(run_id)) else {
            return Ok(false);
        };
        if !rules::is_active_run(target)
            || target.provider_instance_id == chosen.instance_id
            || self.stop_reached(run_id).await?
        {
            return Ok(false);
        }
        let (threads, sessions) = (
            &self.records.provider_threads,
            &self.records.provider_sessions,
        );
        if let Some(turns) = rules::provider_turn_capabilities(threads, sessions, target) {
            return Ok(rules::provider_switch_waits_for_turn(turns));
        }
        let adapter = self.dispatch_adapter(&target.provider_instance_id).await?;
        let turns = self.capabilities(&adapter).await?.turns;
        Ok(rules::provider_switch_waits_for_turn(&turns))
    }

    /// Starts the run, or queues it behind the one that must come first.
    async fn deliver(
        mut self,
        mode: DispatchMode,
        mut selection: ModelSelection,
        continued_task: Option<NodeId>,
        ahead: Ahead,
    ) -> Result<(), DispatchError> {
        let deferred_start = match &mode {
            DispatchMode::DeferStart(defer) => Some(value(&defer.workspace_strategy).cloned()),
            _ => None,
        };
        let active = self
            .records
            .runs
            .iter()
            .find(|run| rules::is_active_run(run));
        let missing_worktree = match active {
            None if deferred_start.is_none() => self.worktree_missing_run(),
            _ => None,
        };
        let thread_id = &self.message.thread_id;
        if active.is_none() && missing_worktree.is_none() && deferred_start.is_none() && {
            self.services.holds.get()
        }
        .is_some_and(|holds| holds.is_held(thread_id))
        {
            return Err(self.fail(format!(
                "Thread {thread_id} is still preparing its worktree. Send the message once its worktree is set up."
            )));
        }
        let continues = value(&self.message.restart_continuation_of_run_id).is_some();
        let rewinding = { self.services.queue.get() }
            .filter(|_| !continues)
            .and_then(|queue| queue.start_after_rewind(thread_id))
            .and_then(|run_id| self.run(&run_id))
            .filter(|run| run.status == RunStatus::Queued);
        // A message whose turn already ended still keeps its place in the queue.
        let source = value(&self.message.steer_follow_up_of_run_id).and_then(|id| self.run(id));
        let behind = { active.or(missing_worktree).or(source).or(rewinding) }.cloned();
        // It keeps the thread's selection, as it did before it was queued.
        let behind_source =
            behind.is_some() && behind.as_ref().map(|run| &run.id) == source.map(|run| &run.id);
        let setup_failed = missing_worktree.is_some();

        // What a task or a watch brings goes on with the thread's model, and what
        // a session holds with the one it has.
        let from_provider = self.message.creation_source == CreationSource::Provider;
        let of_a_monitor = matches!(
            self.notification().map(|notice| &notice.source),
            Some(NotificationSource::Monitor(_))
        );
        let wakes =
            self.wake.is_some() || of_a_monitor || (from_provider && self.notification().is_some());
        let names_no_model = value(&self.message.model_selection).is_none();
        let scheduled = value(&self.message.scheduled_task_id).is_some();
        if behind.is_some()
            && !behind_source
            && !wakes
            && names_no_model
            && ahead.stop.is_none()
            && ahead.steer_when_ready.is_none()
        {
            let tail = rules::queue_tail_model_selection(&self.records);
            // A queued run can name an instance that was removed since.
            let known = match self.services.adapters.get() {
                Some(adapters) => adapters.list().await.contains(&tail.instance_id),
                None => false,
            };
            selection = match known {
                true => tail.clone(),
                false => self.records.thread.model_selection.clone(),
            };
        }
        self.goal_is_supported(&selection.instance_id).await?;
        let released = self.release_held_queue();
        let delivery = Delivery {
            selection,
            // A message that names no model runs on the thread's pick when it
            // starts, not on a copy from now.
            follows_thread_selection: names_no_model && (scheduled || (behind.is_some() && !wakes)),
            continued_task,
            ahead,
        };
        match behind {
            Some(run) => queue::queue(self, delivery, &run, setup_failed, released).await,
            None => start::start(self, delivery, deferred_start).await,
        }
    }

    /// After a failed worktree setup messages wait for a worktree instead of
    /// starting in the project's own folder.
    fn worktree_missing_run(&self) -> Option<&Run> {
        rules::latest_executed_run(&self.records.runs).filter(|run| {
            matches!(run.status, RunStatus::Failed | RunStatus::Interrupted)
                && run.started_at.is_none()
                && matches!(
                    value(&run.workspace_preparation),
                    Some(WorkspaceStrategy::Worktree(_))
                )
                && self.records.thread.worktree_path.is_none()
        })
    }

    pub fn sent_from_client(&self) -> bool {
        self.message.created_by == Actor::User
            && matches!(
                self.message.creation_source,
                CreationSource::Web | CreationSource::Mobile
            )
            && value(&self.message.scheduled_task_id).is_none()
            && value(&self.message.steer_follow_up_of_run_id).is_none()
    }

    /// A message from a client resumes a held queue. Returns whether it did.
    fn release_held_queue(&mut self) -> bool {
        let records = &self.records;
        if !self.sent_from_client()
            || self.cx.preserve_queue_hold
            || rules::worktree_setup_pending(&records.thread, &records.runs)
        {
            return false;
        }
        let now = self.cx.now();
        let held = records
            .runs
            .iter()
            .filter(|run| run.status == RunStatus::Queued && run.queue_held == Some(Some(true)));
        let mut released = false;
        for run in held {
            let mut run = run.clone();
            run.queue_held = Some(Some(false));
            let (id, instance) = (run.id.clone(), run.provider_instance_id.clone());
            let body = EventBody::RunUpdated(Box::new(run));
            let event = EventDraft::new(records.thread.id.clone(), now, body);
            self.cx.emit(event.run(id).instance(instance));
            released = true;
        }
        released
    }

    /// The folder the run's checkpoints are taken in.
    pub async fn checkpoint_cwd(
        &self,
        selection: &ModelSelection,
        session_cwd: Option<&str>,
    ) -> Result<String, DispatchError> {
        let thread = &self.records.thread;
        let cwd = ask::policy_cwd(self.services, self.cx, self.command, thread, selection);
        if let Some(cwd) = cwd.await? {
            return Ok(cwd);
        }
        if let Some(cwd) = session_cwd {
            return Ok(cwd.to_owned());
        }
        if let Some(cwd) = &thread.worktree_path {
            return Ok(cwd.as_str().to_owned());
        }
        let own = std::env::current_dir().map_err(|error| failed(self.cx, self.command, error))?;
        Ok(own.to_string_lossy().into_owned())
    }

    /// Transfers of a kind that wait for this thread's next run.
    pub fn waits_for_transfer(&self, kind: TransferType) -> bool {
        self.records.context_transfers.iter().any(|transfer| {
            transfer.r#type == kind
                && transfer.target_thread_id == self.records.thread.id
                && transfer.status == TransferStatus::Pending
        })
    }
}

fn active_provider_thread(records: &ThreadRecords) -> Option<&ProviderThread> {
    let active = records.thread.active_provider_thread_id.as_ref()?;
    records.provider_threads.iter().find(|t| &t.id == active)
}
