//! The outbox effects that start turns (`EffectWorker.ts:113-180, 489-532`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use talia_contracts::{
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
};
use talia_kernel::{
    Cause, EffectError, EffectHandler, EffectRequest, LaunchSlot, PendingEffect, RecordFilter,
    SessionTransition, Subscription, TurnStarter, cause,
};
use talia_model::*;
use talia_provider::InterruptTurn;
use tokio_util::sync::CancellationToken;

use crate::{Services, Starter};

/// How long an interrupted turn has to end (`INTERRUPT_CONFIRMATION_TIMEOUT`).
const CONFIRMATION: Duration = Duration::from_secs(2);

/// `provider-turn.start`
pub struct StartTurnEffect {
    starter: Arc<Starter>,
}

impl StartTurnEffect {
    pub fn new(starter: Arc<Starter>) -> Self {
        Self { starter }
    }

    async fn run(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
        slot: Option<LaunchSlot>,
    ) -> Result<(), EffectError> {
        let EffectRequest::TurnStart { run_id } = &effect.request else {
            return Err(unexpected(effect));
        };
        let started = start(&self.starter, &effect.thread_id, run_id, will_retry, slot);
        // Once the run is shown as running it goes on without this effect.
        cancelled
            .run_until_cancelled(started)
            .await
            .unwrap_or(Ok(()))
    }
}

#[async_trait]
impl EffectHandler for StartTurnEffect {
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        self.run(effect, will_retry, cancelled, None).await
    }

    async fn execute_in_slot(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
        slot: LaunchSlot,
    ) -> Result<(), EffectError> {
        self.run(effect, will_retry, cancelled, Some(slot)).await
    }
}

async fn start(
    starter: &Starter,
    thread: &ThreadId,
    run: &RunId,
    will_retry: bool,
    slot: Option<LaunchSlot>,
) -> Result<(), EffectError> {
    match slot {
        Some(slot) => starter.start_in_slot(thread, run, will_retry, slot).await,
        None => starter.start(thread, run, will_retry).await,
    }
}

/// `provider-turn.restart`: stops the turn that runs and starts the run's next
/// attempt.
pub struct RestartTurn {
    services: Services,
    starter: Arc<Starter>,
}

impl RestartTurn {
    pub fn new(services: Services, starter: Arc<Starter>) -> Self {
        Self { services, starter }
    }

    async fn restart(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        slot: Option<LaunchSlot>,
    ) -> Result<(), EffectError> {
        let EffectRequest::TurnRestart {
            provider_session_id,
            provider_thread_id,
            provider_turn_id,
            interrupted_attempt_id,
            run_id,
            session_transition,
        } = &effect.request
        else {
            return Err(unexpected(effect));
        };
        let replacement = match session_transition {
            Some(SessionTransition::Replace {
                replacement_provider_session_id: id,
            }) => Some(id),
            _ => None,
        };
        let target = Target {
            thread_id: &effect.thread_id,
            session_id: provider_session_id,
            replacement,
            provider_thread_id,
            turn_id: provider_turn_id,
            attempt_id: interrupted_attempt_id,
        };
        let detail = match session_transition {
            None => None,
            Some(SessionTransition::Replace { .. }) => {
                Some("Selection change requires a provider session restart.")
            }
            Some(SessionTransition::Detach) => {
                Some("Provider thread handoff replaced this session binding.")
            }
        };
        // Until this went well the old process may still work on the turn, so a
        // failure must not start another.
        let stopped = async {
            self.stop(&target).await?;
            if let Some(detail) = detail {
                let sessions = self.services.sessions.get();
                let detached =
                    sessions.detach(target.session_id, target.thread_id, Some(detail.to_owned()));
                detached.await.map_err(cause)?;
            }
            Ok::<_, Cause>(())
        };
        stopped.await.map_err(|error| EffectError {
            message: format!("Failed to restart provider turn {provider_turn_id}."),
            retry: true,
            cause: Some(error),
        })?;
        start(&self.starter, &effect.thread_id, run_id, will_retry, slot).await
    }

    /// `interruptAndAwaitTerminal`, `ProviderTurnControlService.ts:354-395`
    async fn stop(&self, target: &Target<'_>) -> Result<(), Cause> {
        let records = self.read(target).await?;
        let mut threads = records.provider_threads.into_iter();
        let thread = threads.find(|thread| {
            let session = thread.provider_session_id.as_ref();
            thread.id == *target.provider_thread_id
                && session.is_some()
                && (session == Some(target.session_id) || session == target.replacement)
        });
        let mut turns = records.provider_turns.into_iter();
        let turn = turns.find(|turn| {
            turn.id == *target.turn_id && turn.provider_thread_id == *target.provider_thread_id
        });
        let (Some(mut thread), Some(turn)) = (thread, turn) else {
            return Err(cause(
                "The recorded provider execution target is no longer valid.",
            ));
        };
        if turn.status != TurnStatus::Running {
            return Ok(());
        }
        let sessions = self.services.sessions.get();
        let Some(session) = sessions.get(target.session_id).await else {
            let turn = turn.id.as_str();
            tracing::warn!(turn, "no live session has the turn to restart");
            return Ok(());
        };
        // The command may have stored the replacement already; the old session
        // still has the turn.
        thread.provider_session_id = Some(target.session_id.clone());
        let interrupted = session.interrupt_turn(InterruptTurn {
            provider_thread: thread,
            provider_turn_id: turn.id.clone(),
            request_runtime_restart: false,
        });
        interrupted.await.map_err(cause)?;
        let clock = &self.services.env.get().clock;
        match talia_prims::timeout(&**clock, CONFIRMATION, self.ended(target)).await {
            Some(ended) => ended,
            None => Err(cause(format!(
                "Provider turn {} did not terminalize before restart.",
                turn.id
            ))),
        }
    }

    async fn ended(&self, target: &Target<'_>) -> Result<(), Cause> {
        let sink = self.services.sink.get();
        let sequence = sink.latest_sequence(Some(target.thread_id)).await;
        let mut events = sink.subscribe(Subscription {
            thread_id: Some(target.thread_id.clone()),
            after_sequence: sequence.map_err(cause)?,
            ..Subscription::default()
        });
        loop {
            let records = self.read(target).await?;
            let running = |turn: &ProviderTurn| {
                turn.id == *target.turn_id && turn.status == TurnStatus::Running
            };
            let attempt_running = |attempt: &RunAttempt| {
                attempt.id == *target.attempt_id && attempt.status == AttemptStatus::Running
            };
            if !records.provider_turns.iter().any(running)
                && !records.attempts.iter().any(attempt_running)
            {
                return Ok(());
            }
            loop {
                let event = events.next().await;
                let event = event.ok_or_else(|| cause("the event stream ended"))?;
                if matches!(
                    event.map_err(cause)?.event.body,
                    EventBody::ProviderTurnUpdated(_) | EventBody::RunAttemptUpdated(_)
                ) {
                    break;
                }
            }
        }
    }

    async fn read(&self, target: &Target<'_>) -> Result<ThreadRecords, Cause> {
        let fields = [
            RecordField::ProviderThreads,
            RecordField::ProviderTurns,
            RecordField::Attempts,
        ];
        let filter = RecordFilter {
            provider_thread_ids: Some(vec![target.provider_thread_id.clone()]),
            provider_turn_ids: Some(vec![target.turn_id.clone()]),
            attempt_ids: Some(vec![target.attempt_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.services.reads.get();
        let records = reads.thread_records(target.thread_id, &fields, filter);
        records.await.map_err(cause)
    }
}

struct Target<'a> {
    thread_id: &'a ThreadId,
    session_id: &'a ProviderSessionId,
    replacement: Option<&'a ProviderSessionId>,
    provider_thread_id: &'a ProviderThreadId,
    turn_id: &'a ProviderTurnId,
    attempt_id: &'a RunAttemptId,
}

#[async_trait]
impl EffectHandler for RestartTurn {
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        cancelled
            .run_until_cancelled(self.restart(effect, will_retry, None))
            .await
            .unwrap_or(Ok(()))
    }

    async fn execute_in_slot(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
        slot: LaunchSlot,
    ) -> Result<(), EffectError> {
        cancelled
            .run_until_cancelled(self.restart(effect, will_retry, Some(slot)))
            .await
            .unwrap_or(Ok(()))
    }
}

fn unexpected(effect: &PendingEffect) -> EffectError {
    EffectError {
        message: format!("{} is not a turn to start", effect.request.kind()),
        retry: false,
        cause: None,
    }
}
