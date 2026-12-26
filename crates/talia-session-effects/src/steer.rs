//! A message for a turn that runs (`ProviderTurnControlService.ts:398-518`), and
//! the new turn it becomes when that turn did not take it
//! (`EffectWorker.ts:371-488`).

use talia_contracts::{
    OrchestrationV2CommandMessageDispatch as MessageDispatch,
    OrchestrationV2CommandMessageDispatchDelegatedCompletion as SentCompletion,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeQueueAfterActive as QueueAfterActive,
    OrchestrationV2CommandNotificationDeliveryAccept as DeliveryAccept,
    OrchestrationV2ConversationMessageDelegatedCompletion as Completion,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2ProviderTurnStatus as TurnStatus, lit,
};
use talia_kernel::{Cause, EffectRequest, PendingEffect, RecordFilter, cause};
use talia_model::*;
use talia_provider::{AdapterError, SteerTurn, TurnMessage};
use talia_rules::{
    PromptMessage, Sender, is_launch_completion, message_reference,
    project_composer_context_for_provider, resolve_project_provider_instance_enabled,
    with_message_sender_note,
};

use crate::Services;
use crate::control::{ControlError, Loaded, Target, Why};
use crate::effects::Effects;

impl Effects {
    pub(crate) async fn steer(&self, effect: &PendingEffect) -> Result<(), Cause> {
        let EffectRequest::TurnSteer {
            provider_session_id,
            provider_thread_id,
            provider_turn_id,
            message_id,
            model_selection,
            steer_follow_up_after_run_ordinal: after_run,
        } = &effect.request
        else {
            return Ok(());
        };
        let target = Target {
            thread_id: &effect.thread_id,
            session_id: provider_session_id,
            provider_thread_id,
            turn_id: provider_turn_id,
        };
        let services = &self.services;
        let steered = services
            .steer(&target, message_id, model_selection.as_ref())
            .await;
        let Err(error) = steered else {
            return self.accept_delivery(effect, message_id).await;
        };
        if !matches!(error.why, Why::TurnCompleted | Why::SteerDeclined) {
            return Err(cause(error));
        }
        // The message starts a turn of its own.
        let message = services.message(&effect.thread_id, message_id).await?;
        let Some(message) = message else {
            return Err(cause(error));
        };
        let run = match &message.run_id {
            Some(run_id) => services.run(&effect.thread_id, run_id).await?,
            None => None,
        };
        let Some((thread, run)) = run else {
            return Err(cause(error));
        };
        let selection = if error.why == Why::SteerDeclined && model_selection.is_some() {
            model_selection.clone()
        } else {
            let of_tasks = message.delegated_completion.iter().flatten().next();
            of_tasks.map(|_| run.model_selection.clone())
        };
        let instance = selection.as_ref().unwrap_or(&thread.model_selection);
        let instance = &instance.instance_id;
        let settings = services.settings.get().current();
        if !resolve_project_provider_instance_enabled(&settings, Some(&thread.project_id), instance)
        {
            // It cannot run again; the result of the completed turn stands.
            let (thread, message) = (thread.id.as_str(), message.id.as_str());
            let instance = instance.as_str();
            tracing::info!(
                thread,
                message,
                instance,
                "a disabled agent gets no new turn"
            );
            return Ok(());
        }
        let follow_up = MessageDispatch {
            r#type: lit::MessageDispatch,
            notification: message.notification,
            guest_message_id: None,
            created_by: message.created_by,
            creation_source: message.creation_source,
            scheduled_task_id: message.scheduled_task_id,
            sender_thread_id: message.sender_thread_id,
            linked_sender: message.linked_sender,
            idle_compaction: None,
            retry_of_run_id: None,
            done_task_ids: None,
            fresh_context: None,
            output_schema: None,
            command_id: command_id("steer-follow-up", &effect.id)?,
            thread_id: effect.thread_id.clone(),
            message_id: message.id,
            text: message.text,
            context: message.context,
            attachments: message.attachments,
            title_seed: None,
            model_selection: selection.map(Some),
            source_plan_ref: None,
            restart_continuation_of_run_id: None,
            usage_limit_continuation_of_run_id: None,
            manual_continuation_of_run_id: None,
            // Tells the decision whose Stop to look for: the turn may have
            // completed while a Stop was on its way.
            steer_follow_up_of_run_id: Some(Some(run.id)),
            steer_follow_up_after_run_ordinal: after_run.map(Some),
            usage_limit_recovery_request_id: None,
            delivery_intent: None,
            explicit_queue: None,
            delegated_completion: message
                .delegated_completion
                .flatten()
                .map(|completion| Some(sent(completion))),
            dispatch_mode: DispatchMode::QueueAfterActive(QueueAfterActive {
                r#type: lit::QueueAfterActive,
            }),
        };
        self.dispatch(ClientCommand::MessageDispatch(Box::new(follow_up)))
            .await
    }

    /// The results of delegated tasks were delivered.
    async fn accept_delivery(
        &self,
        effect: &PendingEffect,
        message_id: &MessageId,
    ) -> Result<(), Cause> {
        let message = self.services.message(&effect.thread_id, message_id).await?;
        let Some(message) = message.filter(|it| matches!(it.delegated_completion, Some(Some(_))))
        else {
            return Ok(());
        };
        let accept = ClientCommand::NotificationDeliveryAccept(DeliveryAccept {
            r#type: lit::NotificationDeliveryAccept,
            command_id: command_id("mailbox-accepted", &effect.id)?,
            thread_id: effect.thread_id.clone(),
            message_id: message.id,
        });
        self.dispatch(accept).await
    }
}

/// The same on every attempt, so that a repeated effect sends one message.
fn command_id(what: &str, effect_id: &str) -> Result<CommandId, Cause> {
    CommandId::new(format!("command:{what}:{effect_id}")).map_err(cause)
}

fn sent(completion: Completion) -> SentCompletion {
    SentCompletion {
        parent_run_id: completion.parent_run_id,
        generation: completion.generation,
        task_ids: completion.task_ids,
    }
}

impl Services {
    async fn message(
        &self,
        thread_id: &ThreadId,
        message_id: &MessageId,
    ) -> Result<Option<Message>, Cause> {
        let filter = RecordFilter {
            message_ids: Some(vec![message_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.reads.get();
        let records = reads.thread_records(thread_id, &[RecordField::Messages], filter);
        let mut messages = records.await.map_err(cause)?.messages.into_iter();
        Ok(messages.find(|message| message.id == *message_id))
    }

    async fn run(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<Option<(Thread, Run)>, Cause> {
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.reads.get();
        let records = reads.thread_records(thread_id, &[RecordField::Runs], filter);
        let records = records.await.map_err(cause)?;
        let mut runs = records.runs.into_iter();
        let run = runs.find(|run| run.id == *run_id);
        Ok(run.map(|run| (records.thread, run)))
    }

    /// The run whose current attempt this is.
    async fn run_of(
        &self,
        target: &Target<'_>,
        attempt_id: &RunAttemptId,
    ) -> Result<Option<Run>, Cause> {
        let attempts = self.turn_records(target, Some(attempt_id)).await?.attempts;
        let attempt = attempts.into_iter().find(|it| it.id == *attempt_id);
        let Some(attempt) = attempt else {
            return Ok(None);
        };
        let run = self.run(target.thread_id, &attempt.run_id).await?;
        let run = run.map(|(_, run)| run);
        Ok(run.filter(|run| run.active_attempt_id.as_ref() == Some(attempt_id)))
    }

    /// Whether the parent still waits for exactly this delivery.
    async fn still_wanted(
        &self,
        thread_id: &ThreadId,
        message: &Message,
        completion: &Completion,
    ) -> Result<bool, Cause> {
        let parent = self.run(thread_id, &completion.parent_run_id).await?;
        let cohort = parent.and_then(|(_, run)| run.delegated_completion.flatten());
        Ok(cohort.is_some_and(|cohort| {
            cohort.disposition == Disposition::Open
                && cohort.delivery.is_some_and(|delivery| {
                    delivery.message_id == message.id
                        && delivery.generation == completion.generation
                        && !delivery.task_ids.is_empty()
                })
        }))
    }

    async fn steer(
        &self,
        target: &Target<'_>,
        message_id: &MessageId,
        selection: Option<&ModelSelection>,
    ) -> Result<(), ControlError> {
        let failed = |error| target.error("steer", error);
        let message = self.message(target.thread_id, message_id).await;
        let message = message.map_err(failed)?;
        if let Some(message) = &message
            && let Some(Some(completion)) = &message.delegated_completion
        {
            let wanted = self.still_wanted(target.thread_id, message, completion);
            if !wanted.await.map_err(failed)? {
                return Ok(());
            }
        }
        let Loaded {
            provider_thread,
            turn,
        } = self.load(target).await.map_err(failed)?;
        let run = match &turn.run_attempt_id {
            Some(attempt) => self.run_of(target, attempt).await.map_err(failed)?,
            None => None,
        };
        // Between two turns of the agent the run goes on and takes messages.
        let runs = turn.status == TurnStatus::Running
            || run
                .as_ref()
                .is_some_and(|run| run.status == RunStatus::Running);
        if !runs {
            return Err(ControlError {
                why: completed(turn.status),
                ..failed(cause(
                    "The provider turn ended before the steering message was delivered.",
                ))
            });
        }
        let Some(session) = self.sessions.get().get(target.session_id).await else {
            let gone = format!("Provider session {} is not active.", target.session_id);
            return Err(failed(cause(gone)));
        };
        let (Some(message), Some(run)) = (message, run) else {
            return Err(failed(cause(
                "The persisted steering message or target run is missing.",
            )));
        };
        let reference = if session.features().prefers_message_references {
            message_reference(PromptMessage::Message(&message), false)
        } else {
            None
        };
        let text = reference.as_ref().unwrap_or(&message.text);
        let context = message.context.as_ref().and_then(Option::as_ref);
        let records = context.map_or(&[][..], |context| &context.records[..]);
        // Chips and quoted answers become text for the agent.
        let text = project_composer_context_for_provider(text, records);
        let text = with_message_sender_note(Sender::of_message(&message), &text).into_owned();
        let app_context = match self.app_notes.get() {
            Some(notes) => notes.for_provider(target.thread_id).await,
            None => Vec::new(),
        };
        let steered = session.steer_turn(SteerTurn {
            thread_id: target.thread_id.clone(),
            run_id: run.id,
            provider_thread,
            provider_turn_id: turn.id,
            requeued_if_unread: is_launch_completion(&message),
            message: TurnMessage {
                message_id: message.id,
                text,
                attachments: message.attachments,
                created_by: message.created_by.as_str().to_owned(),
                creation_source: message.creation_source.as_str().to_owned(),
                scheduled_task_id: message.scheduled_task_id.flatten().map(|id| id.to_string()),
                sender_thread_id: message.sender_thread_id.flatten(),
                carried_steers: Vec::new(),
            },
            model_selection: selection.cloned(),
            app_context,
        });
        let Err(error) = steered.await else {
            return Ok(());
        };
        let why = if matches!(error, AdapterError::SteerDeclined { .. }) {
            Why::SteerDeclined
        } else {
            let records = self.turn_records(target, None).await.map_err(failed)?;
            let mut turns = records.provider_turns.iter();
            let turn = turns.find(|turn| turn.id == *target.turn_id);
            turn.map_or(Why::Other, |turn| completed(turn.status))
        };
        Err(ControlError {
            why,
            ..failed(cause(error))
        })
    }
}

fn completed(status: TurnStatus) -> Why {
    if status == TurnStatus::Completed {
        Why::TurnCompleted
    } else {
        Why::Other
    }
}
