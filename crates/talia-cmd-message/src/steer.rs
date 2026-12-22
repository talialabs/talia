//! A message for the turn that runs (`dispatchSteerIntoRun`,
//! `Orchestrator.ts:7608-8514`): it joins the turn, or restarts it when the
//! agent cannot take it otherwise.

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2ExecutionNodeKind as NodeKind,
    OrchestrationV2ExecutionNodeStatus as NodeStatus, OrchestrationV2ModelSwitch as ModelSwitch,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RunAttemptReason as AttemptReason,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherRequest,
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2SecretRequestStatus as SecretStatus,
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemUserMessage as UserMessage,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_kernel::{
    ContextHandoffs, Decide, DispatchError, EffectRequest, HandoffRun, RecordFilter,
    RestartHistory, SessionTransition, SwitchHandoff, SwitchTransition, cause,
};
use talia_model::*;
use talia_provider::{SelectionTransition, SessionRuntime};
use talia_rules::{self as rules, CapabilityCheck, SteeringExecution};

use crate::ask::{self, adapter, next_item_ordinal, stop_reached};
use crate::dispatch::wake_tasks;
use crate::records::root_scope;
use crate::refuse::{failed, handing_over, unbuilt, value};
use crate::{Services, guards};

/// One message for one running turn.
pub(crate) struct Steer<'a, 'd> {
    pub services: &'a Services,
    pub cx: &'a mut Decide<'d>,
    pub command: &'a Command,
    pub records: &'a ThreadRecords,
    /// What the message was sent with. The agent may take it for the turn.
    pub selection: &'a ModelSelection,
    pub target_run_id: &'a RunId,
    /// The message to store. Its run, node and times are set here.
    pub message: Message,
    /// It waited in the queue before.
    pub promoted: bool,
    pub force_restart: bool,
}

/// The turn a message joins, once it is known that it can.
struct Target<'a> {
    run: &'a Run,
    root_node_id: &'a NodeId,
    provider_thread: &'a ProviderThread,
    session_id: &'a ProviderSessionId,
    turn: &'a ProviderTurn,
    session: Arc<dyn SessionRuntime>,
}

/// Where the message and its card are stored.
struct Place<'a> {
    run_id: &'a RunId,
    node_id: &'a NodeId,
    provider_thread_id: &'a ProviderThreadId,
    provider_turn_id: Option<&'a ProviderTurnId>,
    instance: &'a ProviderInstanceId,
}

/// `ensureSteeringMessage`: text that needs a turn of its own.
pub(crate) fn can_steer(
    cx: &Decide<'_>,
    command: &Command,
    text: &str,
    attachments: &[ChatAttachment],
) -> Result<(), DispatchError> {
    guards::within_turn_input_limit(cx, command, text)?;
    let what = if rules::is_compaction_command(text, attachments) {
        "Context compaction"
    } else if rules::is_native_maintenance_command(text, attachments) {
        "Signing out"
    } else if rules::parse_goal_command(text, attachments).is_some() {
        "Goal commands"
    } else {
        return Ok(());
    };
    Err(failed(
        cx,
        command,
        format!(
            "{what} must run as a separate turn. Queue it or wait for the active turn to finish."
        ),
    ))
}

/// Refuses to leave a message for the turn of an agent that takes none.
pub(crate) async fn ensure_steers(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    instance: &ProviderInstanceId,
) -> Result<(), DispatchError> {
    let adapter = ask::dispatch_adapter(services, cx, command, instance).await?;
    let capabilities = adapter.capabilities().await;
    let check = CapabilityCheck {
        command_id: command.command_id(),
        thread_id: command.thread_id(),
        provider_instance_id: instance,
        capabilities: &capabilities.map_err(|error| failed(cx, command, error))?,
    };
    let steers = check.decide_steering_execution(false);
    steers.map(drop).map_err(|error| failed(cx, command, error))
}

/// A parked steer is delivered later without its sender's limit, into a turn
/// whose modes are not known yet. Only a caller allowed any turn may leave one
/// (`limitForbidsParkedSteer`).
pub(crate) fn limit_forbids_parked(cx: &Decide<'_>) -> bool {
    let any = (RuntimeMode::FullAccess, ProviderInteractionMode::Default);
    cx.mode_limit
        .is_some_and(|limit| exceeded_mode(limit, any).is_some())
}

/// `exceededDispatchModeLimit`.
fn exceeded_mode(
    limit: (RuntimeMode, ProviderInteractionMode),
    modes: (RuntimeMode, ProviderInteractionMode),
) -> Option<&'static str> {
    let rank = |mode| match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    };
    if rank(modes.0) > rank(limit.0) {
        Some("runtime")
    } else if modes.1 == ProviderInteractionMode::Default
        && limit.1 == ProviderInteractionMode::Plan
    {
        Some("interaction")
    } else {
        None
    }
}

impl<'a> Steer<'a, '_> {
    fn fail(&self, why: impl Into<String>) -> DispatchError {
        failed(self.cx, self.command, why.into())
    }

    fn adapter_failed(
        &self,
        instance: &ProviderInstanceId,
        error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> DispatchError {
        DispatchError::Adapter {
            command_id: self.command.command_id().clone(),
            provider_instance_id: instance.clone(),
            cause: Some(cause(error)),
        }
    }

    pub async fn dispatch(self) -> Result<(), DispatchError> {
        let target = self.target().await?;
        let now = self.cx.now();
        let from = &target.run.model_selection;
        let changed = !rules::model_selections_equal(from, self.selection);
        let other_instance = target.run.provider_instance_id != self.selection.instance_id;
        let transition = match changed && !other_instance {
            true => Some(self.selection_transition(&target).await?),
            false => None,
        };
        if let Some(SelectionTransition::Reject { reason }) = &transition {
            return Err(self.fail(reason.clone()));
        }
        // A selection the agent applies with its next turn joins as a steer: a
        // restart would end the turn's own subagents.
        let must_apply_now =
            changed && transition.as_ref() != Some(&SelectionTransition::ApplyOnNextTurn);
        let capabilities = &target.session.provider_session().capabilities;
        let files_need_restart = !self.message.attachments.is_empty()
            && capabilities.turns.active_steering_accepts_attachments == Some(Some(false));
        let check = CapabilityCheck {
            command_id: self.command.command_id(),
            thread_id: self.command.thread_id(),
            provider_instance_id: &target.run.provider_instance_id,
            capabilities,
        };
        let restart = self.force_restart || must_apply_now || files_need_restart;
        let how = check.decide_steering_execution(restart);
        match how.map_err(|error| failed(self.cx, self.command, error))? {
            SteeringExecution::ActiveSteering => self.join(&target, now).await,
            SteeringExecution::InterruptRestart => {
                self.restart(&target, changed, transition, now).await
            }
        }
    }

    /// The turn, or upstream's refusal, in its order.
    async fn target(&self) -> Result<Target<'a>, DispatchError> {
        let (records, command) = (self.records, self.command);
        let Message {
            text, attachments, ..
        } = &self.message;
        let id = self.target_run_id;
        let Some(run) = records.runs.iter().find(|run| run.id == *id) else {
            return Err(self.fail(format!("Target run {id} was not found.")));
        };
        can_steer(self.cx, command, text, attachments)?;
        // An explicit restart already gives up the turn.
        if !self.force_restart && rules::is_slash_command(text, attachments) {
            return Err(self.fail(
                "Commands must run as a separate turn. Queue it or wait for the active turn to finish.",
            ));
        }
        let mut messages = records.messages.iter();
        if let Some(running) = messages.find(|message| message.id == run.user_message_id) {
            let (text, files) = (&running.text, &running.attachments);
            if rules::is_compaction_command(text, files) {
                return Err(
                    self.fail("Wait for context compaction to finish before steering the thread.")
                );
            }
            if rules::is_native_maintenance_command(text, files) {
                return Err(self.fail("Wait for sign-out to finish before steering the thread."));
            }
        }
        let Some(root_node_id) = &run.root_node_id else {
            return Err(self.fail(format!("Target run {id} has no root node.")));
        };
        if run.status != RunStatus::Running {
            let status = run.status.as_str();
            return Err(self.fail(format!(
                "Target run {id} is {status} and cannot be steered."
            )));
        }
        // The run reads as running until its agent stops, but a message
        // accepted after Stop never reaches the agent.
        if stop_reached(self.cx, command, id).await? {
            return Err(self.fail(format!(
                "Target run {id} is stopping and cannot be steered."
            )));
        }
        let thread = rules::provider_thread_for_run(&records.provider_threads, run);
        let bound = thread.and_then(|thread| Some((thread, thread.provider_session_id.as_ref()?)));
        let Some((provider_thread, session_id)) = bound else {
            let thread = run.provider_thread_id.as_ref();
            let thread = thread.map_or("null", ProviderThreadId::as_str);
            return Err(self.fail(format!(
                "Provider thread {thread} has no active provider session for steering."
            )));
        };
        let turn = records.provider_turns.iter().find(|turn| {
            turn.run_attempt_id == run.active_attempt_id && turn.status == TurnStatus::Running
        });
        let Some(turn) = turn else {
            return Err(self.fail(format!(
                "No running provider turn found for active run {id}."
            )));
        };
        let session = match self.services.sessions.get() {
            Some(sessions) => sessions.get(session_id).await,
            None => None,
        };
        let Some(session) = session else {
            return Err(self.fail(format!("Provider session {session_id} is not active.")));
        };
        Ok(Target {
            run,
            root_node_id,
            provider_thread,
            session_id,
            turn,
            session,
        })
    }

    async fn selection_transition(
        &self,
        target: &Target<'_>,
    ) -> Result<SelectionTransition, DispatchError> {
        let instance = &target.run.provider_instance_id;
        let adapter = adapter(self.services, instance).await;
        let adapter = adapter.map_err(|error| self.adapter_failed(instance, error))?;
        let capabilities = &target.session.provider_session().capabilities;
        let from = &target.run.model_selection;
        let planned = adapter.plan_selection_transition(from, self.selection, capabilities);
        planned
            .await
            .map_err(|error| self.adapter_failed(instance, error))
    }

    /// The message joins the turn.
    async fn join(mut self, target: &Target<'_>, now: Timestamp) -> Result<(), DispatchError> {
        self.refuse_above_limit(target.run)?;
        self.refuse_open_question(target.turn)?;
        let (records, selection) = (self.records, self.selection);
        let thread = &records.thread;
        // Only a message someone sent carries a selection and answers a card;
        // the results of the server's own work do neither.
        let sent = value(&self.message.delegated_completion).is_none()
            && value(&self.message.notification).is_none();
        let same_instance = thread.provider_instance_id == selection.instance_id;
        let same = rules::model_selections_equal(&thread.model_selection, selection);
        if sent && !(same_instance && same) {
            self.select(same_instance, now);
        }
        if sent
            && self.message.created_by == talia_contracts::OrchestrationV2Actor::User
            && value(&self.message.scheduled_task_id).is_none()
        {
            self.dismiss_secret_requests(target.run, now).await?;
        }
        let ordinal = self.next_ordinal().await?;
        // The agent says when it has read the message.
        let awaits_receipt = target.session.features().reports_steer_acceptance
            && value(&self.message.delegated_completion).is_none()
            && (sent || rules::is_launch_completion(&self.message));
        let place = Place {
            run_id: &target.run.id,
            node_id: target.root_node_id,
            provider_thread_id: &target.provider_thread.id,
            provider_turn_id: Some(&target.turn.id),
            instance: &target.run.provider_instance_id,
        };
        let request = EffectRequest::TurnSteer {
            provider_session_id: target.session_id.clone(),
            provider_thread_id: target.provider_thread.id.clone(),
            provider_turn_id: target.turn.id.clone(),
            message_id: self.message.id.clone(),
            model_selection: sent.then(|| selection.clone()),
            steer_follow_up_after_run_ordinal: Some(
                { records.runs.iter() }
                    .map(|run| run.ordinal)
                    .max()
                    .unwrap_or(0),
            ),
        };
        self.append(&place, ordinal, awaits_receipt, None, now)
            .await?;
        let what = format!("provider-turn.steer:{}", target.turn.id);
        self.cx.effect(self.command, &what, request);
        Ok(())
    }

    /// The modes the turn runs in are those it started with. One that recorded
    /// none is taken as unrestricted (`turnStartedModes`).
    fn refuse_above_limit(&self, run: &Run) -> Result<(), DispatchError> {
        let Some(limit) = self.cx.mode_limit else {
            return Ok(());
        };
        let attempt = { self.records.attempts.iter() }
            .find(|attempt| Some(&attempt.id) == run.active_attempt_id.as_ref());
        let started = attempt.and_then(|attempt| value(&attempt.started_modes));
        let modes = started.map_or(
            (RuntimeMode::FullAccess, ProviderInteractionMode::Default),
            |modes| (modes.runtime_mode, modes.interaction_mode),
        );
        match exceeded_mode(limit, modes) {
            None => Ok(()),
            Some(mode) => Err(DispatchError::AboveModeLimit {
                command_id: self.command.command_id().clone(),
                thread_id: self.command.thread_id().clone(),
                mode,
                runtime_mode: modes.0,
                interaction_mode: modes.1,
            }),
        }
    }

    /// Another agent's message never reaches a question the turn waits on.
    fn refuse_open_question(&self, turn: &ProviderTurn) -> Result<(), DispatchError> {
        if self.promoted || self.message.creation_source != CreationSource::Mcp {
            return Ok(());
        }
        let user_input = RequestKind::Variant1(OtherRequest::UserInput);
        let open: Vec<_> = { self.records.runtime_requests.iter() }
            .filter(|request| {
                request.status == RequestStatus::Pending
                    && request.kind == user_input
                    && matches!(request.response_capability, ResponseCapability::Live(_))
                    && request.provider_turn_id.as_ref() == Some(&turn.id)
            })
            .map(|request| request.id.clone())
            .collect();
        if open.is_empty() {
            return Ok(());
        }
        let thread_id = self.command.thread_id().clone();
        let ids: Vec<&str> = open.iter().map(RuntimeRequestId::as_str).collect();
        let message = format!(
            "Nothing was sent: thread {thread_id} is waiting on a question, and a message cannot reach it. Read the question with t3_pending_request action read, threadId {thread_id}, and requestId {}. Answer it with action respond only when the answer follows from the user's instructions; otherwise ask the user. Never guess an answer.",
            ids.join(" or ")
        );
        Err(DispatchError::SteerBlockedByQuestion {
            command_id: self.command.command_id().clone(),
            thread_id,
            request_ids: open,
            message,
        })
    }

    /// The thread goes on with the message's selection.
    fn select(&mut self, same_instance: bool, now: Timestamp) {
        let mut thread = self.records.thread.clone();
        let instance = self.selection.instance_id.clone();
        thread.provider_instance_id = instance.clone();
        thread.model_selection = self.selection.clone();
        thread.updated_at = now;
        let thread_id = thread.id.clone();
        let body = match same_instance {
            true => EventBody::ThreadModelSelectionUpdated(Box::new(thread)),
            false => EventBody::ThreadProviderSwitched(Box::new(thread)),
        };
        let event = EventDraft::new(thread_id, now, body);
        self.cx.emit(event.instance(instance));
    }

    /// A message ends the wait for a secret the agent asked for
    /// (`dismissPendingSecretRequests`).
    async fn dismiss_secret_requests(
        &mut self,
        run: &Run,
        now: Timestamp,
    ) -> Result<(), DispatchError> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["secret_request"]),
            turn_item_run_id: Some(run.id.clone()),
            turn_item_statuses: Some(vec!["waiting"]),
            ..Default::default()
        };
        let cards = ask::read(self.cx, self.command, &[RecordField::TurnItems], filter).await?;
        for item in cards.turn_items {
            let TurnItem::SecretRequest(mut card) = item else {
                continue;
            };
            if card.secret_status != SecretStatus::Pending {
                continue;
            }
            card.status = ItemStatus::Cancelled;
            card.secret_status = SecretStatus::Cancelled;
            card.completed_at = Some(now);
            card.updated_at = now;
            let node = card.node_id.clone();
            let body = EventBody::TurnItemUpdated(Box::new(TurnItem::SecretRequest(card)));
            let mut event = EventDraft::new(self.command.thread_id().clone(), now, body);
            event.node_id = node;
            let event = event.run(run.id.clone());
            self.cx
                .emit(event.instance(run.provider_instance_id.clone()));
        }
        Ok(())
    }

    async fn next_ordinal(&self) -> Result<u64, DispatchError> {
        let loaded = &self.records.turn_items;
        next_item_ordinal(self.cx, self.command.thread_id(), loaded, false).await
    }

    /// The message and its card (`appendSteeringMessage`).
    async fn append(
        &mut self,
        place: &Place<'_>,
        ordinal: u64,
        awaits_receipt: bool,
        model_switch: Option<ModelSwitch>,
        now: Timestamp,
    ) -> Result<(), DispatchError> {
        let mut message = self.message.clone();
        message.run_id = Some(place.run_id.clone());
        message.node_id = Some(place.node_id.clone());
        message.created_at = now;
        message.updated_at = now;
        let wake = value(&message.delegated_completion);
        let tasks = wake_tasks(self.cx, &message.thread_id, wake).await?;
        let item = UserMessage {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: derive::user_turn_item(&message.id),
            thread_id: message.thread_id.clone(),
            run_id: message.run_id.clone(),
            node_id: message.node_id.clone(),
            provider_thread_id: Some(place.provider_thread_id.clone()),
            provider_turn_id: place.provider_turn_id.cloned(),
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: if awaits_receipt {
                ItemStatus::Pending
            } else {
                ItemStatus::Completed
            },
            title: None,
            started_at: Some(now),
            completed_at: (!awaits_receipt).then_some(now),
            updated_at: now,
            created_by: message.created_by,
            creation_source: message.creation_source,
            r#type: Default::default(),
            message_id: message.id.clone(),
            scheduled_task_id: message.scheduled_task_id.clone(),
            sender_thread_id: message.sender_thread_id.clone(),
            linked_sender: message.linked_sender.clone(),
            idle_compaction: message.idle_compaction,
            workflow_script: None,
            fresh_context: None,
            input_intent: if self.promoted {
                InputIntent::PromotedQueuedToSteer
            } else {
                InputIntent::Steer
            },
            text: message.text.clone(),
            text_omitted: None,
            context: message.context.clone(),
            attachments: message.attachments.clone(),
            model_switch: model_switch.map(Some),
        };
        let item = rules::notification_turn_item(item, &message, &tasks);
        self.emit(place, EventBody::MessageUpdated(Box::new(message)), now);
        self.emit(place, EventBody::TurnItemUpdated(Box::new(item)), now);
        Ok(())
    }

    fn emit(&mut self, place: &Place<'_>, body: EventBody, now: Timestamp) {
        let event = EventDraft::new(self.command.thread_id().clone(), now, body)
            .run(place.run_id.clone())
            .node(place.node_id.clone())
            .instance(place.instance.clone());
        self.cx.emit(event);
    }

    /// The turn stops and the run goes on with the message, as its next
    /// attempt.
    async fn restart(
        mut self,
        target: &Target<'_>,
        changed: bool,
        transition: Option<SelectionTransition>,
        now: Timestamp,
    ) -> Result<(), DispatchError> {
        let (records, selection, old) = (self.records, self.selection, target.run);
        let instance = &selection.instance_id;
        let same_instance = old.provider_instance_id == *instance;
        let resumes = !same_instance
            && target.provider_thread.native_thread_ref.is_some()
            && self.shares_conversations(old).await?;
        let tells = (!same_instance && !resumes)
            || transition == Some(SelectionTransition::CreateWithHandoff);
        self.refuse_delegated_result(old)?;

        let attempts = { records.attempts.iter() }.filter(|attempt| attempt.run_id == old.id);
        let attempt_ordinal = attempts.map(|attempt| attempt.attempt_ordinal).max();
        let attempt_ordinal = attempt_ordinal.unwrap_or(0) + 1;
        let attempt_id = derive::run_attempt(&old.id, attempt_ordinal);
        let node_id = derive::root_node_attempt(&old.id, attempt_ordinal);
        let mut provider_thread = target.provider_thread.clone();
        let mut session_transition = None;
        let mut capabilities = None;
        if tells {
            let base = self.told_thread(target, &attempt_id, now).await?;
            (provider_thread, capabilities) = (base.0, Some(base.1));
            session_transition = Some(SessionTransition::Detach);
        } else if resumes || transition == Some(SelectionTransition::RestartSession) {
            let uuid = self.cx.env.uuids.v4();
            let thread = self.command.thread_id().as_str();
            let id = talia_prims::ids::provider_session(instance.as_str(), thread, &uuid);
            let id = ProviderSessionId::new(id);
            let id = id.map_err(|error| failed(self.cx, self.command, error))?;
            provider_thread.provider_instance_id = instance.clone();
            provider_thread.provider_session_id = Some(id.clone());
            provider_thread.status = ProviderThreadStatus::NotLoaded;
            provider_thread.updated_at = now;
            session_transition = Some(SessionTransition::Replace {
                replacement_provider_session_id: id,
            });
        }
        let ordinal = self.next_ordinal().await?;
        let told = match &capabilities {
            None => None,
            Some(capabilities) => {
                let run = HandoffRun {
                    command_id: self.command.command_id(),
                    run_id: &old.id,
                    node_id: &node_id,
                    selection,
                    capabilities,
                    provider_thread_id: &provider_thread.id,
                    created_by: self.message.created_by,
                    now,
                };
                let told = self.tell(run, target.provider_thread, ordinal).await?;
                let id = Some(&told.handoff.id);
                provider_thread.handoff_ids =
                    rules::append_context_handoff_id(&provider_thread.handoff_ids, id);
                Some(told)
            }
        };
        let thread = &records.thread;
        let cwd = ask::policy_cwd(self.services, self.cx, self.command, thread, selection).await?;
        let cwd = cwd
            .or_else(|| { thread.worktree_path.as_ref() }.map(|path| path.as_str().to_owned()))
            .unwrap_or_else(|| {
                let session = target.session.provider_session();
                session.cwd.as_str().to_owned()
            });
        let scope = root_scope(&thread.id, &old.id, &node_id, &provider_thread.id, cwd, now);

        let old_place = Place {
            run_id: &old.id,
            node_id: target.root_node_id,
            provider_thread_id: &target.provider_thread.id,
            provider_turn_id: None,
            instance: &old.provider_instance_id,
        };
        let current = old.active_attempt_id.as_ref();
        if let Some(attempt) = { records.attempts.iter() }.find(|it| Some(&it.id) == current) {
            let mut attempt = attempt.clone();
            attempt.status = AttemptStatus::Superseded;
            attempt.completed_at = Some(now);
            let body = EventBody::RunAttemptUpdated(Box::new(attempt));
            self.emit(&old_place, body, now);
        }
        if let Some(node) = { records.nodes.iter() }.find(|it| it.id == *target.root_node_id) {
            let mut node = node.clone();
            node.status = NodeStatus::Interrupted;
            node.completed_at = Some(now);
            self.emit(&old_place, EventBody::NodeUpdated(Box::new(node)), now);
        }
        if changed {
            self.select(same_instance, now);
        }
        if session_transition.is_some() {
            let driver = provider_thread.driver.clone();
            let body = EventBody::ProviderThreadUpdated(Box::new(provider_thread.clone()));
            let event = EventDraft::new(thread.id.clone(), now, body);
            let mut event = event.instance(instance.clone());
            event.driver = Some(driver);
            self.cx.emit(event);
        }
        if let Some(told) = &told {
            let handoff = Box::new(told.handoff.clone());
            let transfer = Box::new(told.transfer.clone());
            for body in [
                EventBody::ContextHandoffUpdated(handoff),
                EventBody::ContextTransferCreated(transfer),
            ] {
                let event = EventDraft::new(thread.id.clone(), now, body);
                let event = event.run(old.id.clone()).instance(instance.clone());
                self.cx.emit(event);
            }
        }

        let place = Place {
            run_id: &old.id,
            node_id: &node_id,
            provider_thread_id: &provider_thread.id,
            provider_turn_id: None,
            instance,
        };
        let mut run = old.clone();
        run.provider_instance_id = instance.clone();
        run.model_selection = selection.clone();
        run.provider_thread_id = Some(provider_thread.id.clone());
        run.root_node_id = Some(node_id.clone());
        run.active_attempt_id = Some(attempt_id.clone());
        run.user_message_id = self.message.id.clone();
        run.status = RunStatus::Starting;
        if let Some(told) = &told {
            run.context_handoff_id = Some(told.handoff.id.clone());
        }
        self.emit(&place, EventBody::RunUpdated(Box::new(run)), now);
        let attempt = RunAttempt {
            id: attempt_id,
            native_thread_id: None,
            run_id: old.id.clone(),
            attempt_ordinal,
            root_node_id: node_id.clone(),
            provider_instance_id: instance.clone(),
            provider_thread_id: provider_thread.id.clone(),
            provider_turn_id: None,
            reason: AttemptReason::SteeringRestart,
            status: AttemptStatus::Pending,
            started_at: None,
            completed_at: None,
            started_modes: None,
        };
        self.emit(&place, EventBody::RunAttemptCreated(Box::new(attempt)), now);
        let node = Node {
            id: node_id.clone(),
            thread_id: thread.id.clone(),
            run_id: Some(old.id.clone()),
            parent_node_id: None,
            root_node_id: node_id.clone(),
            kind: NodeKind::RootTurn,
            status: NodeStatus::Pending,
            counts_for_run: true,
            provider_thread_id: Some(provider_thread.id.clone()),
            provider_turn_id: None,
            native_item_ref: None,
            runtime_request_id: None,
            checkpoint_scope_id: scope.as_ref().map(|scope| scope.id.clone()),
            started_at: None,
            completed_at: None,
        };
        self.emit(&place, EventBody::NodeUpdated(Box::new(node)), now);
        if let Some(scope) = scope {
            let body = EventBody::CheckpointScopeCreated(Box::new(scope));
            self.emit(&place, body, now);
        }
        // Measured before the restart, so the run is not its own baseline.
        let mut switch = rules::model_switch_since(records, selection, None);
        let mut ordinal = ordinal;
        if let Some(told) = told {
            let item = EventBody::TurnItemUpdated(Box::new(told.item));
            self.emit(&place, item, now);
            switch = None;
            ordinal += 1;
        }
        self.dismiss_secret_requests(old, now).await?;
        self.append(&place, ordinal, false, switch, now).await?;
        let Some(interrupted) = &old.active_attempt_id else {
            return Err(self.fail(format!(
                "Active run {} has no attempt to interrupt.",
                old.id
            )));
        };
        let request = EffectRequest::TurnRestart {
            provider_session_id: target.session_id.clone(),
            provider_thread_id: target.provider_thread.id.clone(),
            provider_turn_id: target.turn.id.clone(),
            interrupted_attempt_id: interrupted.clone(),
            run_id: old.id.clone(),
            session_transition,
        };
        let what = format!("provider-turn.restart:{}", target.turn.id);
        self.cx.effect(self.command, &what, request);
        Ok(())
    }

    /// Whether another instance can go on with the native conversation of this
    /// run (`ProviderSwitchService.plan`: `restart_and_resume`).
    async fn shares_conversations(&self, run: &Run) -> Result<bool, DispatchError> {
        let handoffs = self.handoffs()?;
        let plan = handoffs.plan_switch(self.records, &run.model_selection, self.selection);
        let plan = plan.await;
        let plan = plan.map_err(|error| self.cx.fail(self.command, error))?;
        Ok(plan.transition == SwitchTransition::RestartAndResume)
    }

    fn handoffs(&self) -> Result<Arc<dyn ContextHandoffs>, DispatchError> {
        let what = "Continuing a thread on another provider";
        let handoffs = self.services.handoffs.get();
        handoffs
            .cloned()
            .ok_or_else(|| unbuilt(self.cx, self.command, what))
    }

    /// The provider thread the run goes on with when its conversation cannot
    /// move there: one it had before, or a new one. With what its provider can
    /// do.
    async fn told_thread(
        &self,
        target: &Target<'_>,
        attempt_id: &RunAttemptId,
        now: Timestamp,
    ) -> Result<(ProviderThread, ProviderCapabilities), DispatchError> {
        let (records, old) = (self.records, target.run);
        let instance = &self.selection.instance_id;
        let adapter_error = |error| DispatchError::Adapter {
            command_id: self.command.command_id().clone(),
            provider_instance_id: instance.clone(),
            cause: Some(error),
        };
        let adapter = adapter(self.services, instance).await;
        let adapter = adapter.map_err(|error| adapter_error(cause(error)))?;
        let capabilities = adapter.capabilities().await;
        let capabilities = capabilities.map_err(|error| adapter_error(cause(error)))?;
        let compactions = ask::compactions(self.cx, records).await?;
        let retired = rules::provider_threads_retired_by_compaction(records, &compactions);
        let roots = rules::root_provider_threads_for_provider(records, instance, &retired);
        let mut roots = roots.into_iter();
        let known = roots.find(|thread| thread.id != target.provider_thread.id);
        let session = match known.and_then(|thread| thread.provider_session_id.clone()) {
            Some(session) => session,
            None => {
                let (cx, command) = (&*self.cx, self.command);
                ask::new_session_id(cx, command, &capabilities, instance)?
            }
        };
        let mut thread = known.cloned().unwrap_or_else(|| ProviderThread {
            id: derive::pending_provider_thread(adapter.driver(), attempt_id),
            driver: adapter.driver().clone(),
            provider_instance_id: instance.clone(),
            provider_session_id: None,
            app_thread_id: Some(records.thread.id.clone()),
            owner_node_id: None,
            native_thread_ref: None,
            native_conversation_head_ref: None,
            status: ProviderThreadStatus::NotLoaded,
            first_run_ordinal: Some(old.ordinal),
            last_run_ordinal: None,
            handoff_ids: Vec::new(),
            forked_from: None,
            pending_background_tasks: Default::default(),
            context_usage: Default::default(),
            native_metadata: Default::default(),
            goal: Default::default(),
            created_at: now,
            updated_at: now,
        });
        thread.provider_session_id = Some(session);
        thread.last_run_ordinal = Some(old.ordinal);
        thread.updated_at = now;
        Ok((thread, capabilities))
    }

    /// The conversation in words, the stopped turn included.
    async fn tell(
        &self,
        run: HandoffRun<'_>,
        from: &ProviderThread,
        ordinal: u64,
    ) -> Result<SwitchHandoff, DispatchError> {
        let input = RestartHistory {
            run,
            records: self.records,
            from,
            ordinal,
        };
        let handoffs = self.handoffs()?;
        let told = handoffs.restart_history(self.cx.reads, self.cx.env, input);
        let told = told.await;
        told.map_err(|error| handing_over(self.cx, self.command, error))
    }

    /// The restart replaces the run's input. For one that carries results of
    /// delegated tasks the parent would have to hear that they landed
    /// (`acceptDelegatedCompletionDelivery`), which is not built.
    fn refuse_delegated_result(&self, run: &Run) -> Result<(), DispatchError> {
        let mut messages = self.records.messages.iter();
        let message = messages.find(|message| message.id == run.user_message_id);
        if message.is_some_and(|message| value(&message.delegated_completion).is_some()) {
            let what = "Restarting a turn that works on delegated results";
            return Err(unbuilt(self.cx, self.command, what));
        }
        Ok(())
    }
}
