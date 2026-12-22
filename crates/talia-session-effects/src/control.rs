//! Finding the turn an effect was stored for, and stopping it
//! (`ProviderTurnControlService.ts`).

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use talia_contracts::{
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
};
use talia_kernel::{Cause, RecordFilter, SubagentTarget, Subscription, cause};
use talia_model::*;
use talia_provider::{AdapterError, InterruptTurn, SessionRuntime, StopSubagent, SubagentOutcome};

use crate::Services;

/// How long a stopped turn has to end (`INTERRUPT_CONFIRMATION_TIMEOUT`).
const CONFIRMATION: Duration = Duration::from_secs(2);

/// The turn as the decision saw it.
pub struct Target<'a> {
    pub thread_id: &'a ThreadId,
    pub session_id: &'a ProviderSessionId,
    pub provider_thread_id: &'a ProviderThreadId,
    pub turn_id: &'a ProviderTurnId,
}

/// `ProviderTurnControlError`
#[derive(Clone, Debug, thiserror::Error)]
#[error("Failed to {operation} provider turn {turn}.")]
pub struct ControlError {
    pub operation: &'static str,
    pub turn: ProviderTurnId,
    pub why: Why,
    #[source]
    pub cause: Cause,
}

/// What a failed call says about the turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The agent never confirmed the stop. Force stop is the way out.
    Unresponsive,
    /// The turn completed before the message reached it.
    TurnCompleted,
    /// The agent did not take the message into this turn.
    SteerDeclined,
    Other,
}

pub struct Loaded {
    pub provider_thread: ProviderThread,
    pub turn: ProviderTurn,
}

impl Target<'_> {
    pub fn error(&self, operation: &'static str, cause: Cause) -> ControlError {
        ControlError {
            operation,
            turn: self.turn_id.clone(),
            why: Why::Other,
            cause,
        }
    }
}

impl Services {
    /// The stored turn, if it still belongs to the session the decision saw.
    pub async fn load(&self, target: &Target<'_>) -> Result<Loaded, Cause> {
        let records = self.turn_records(target, None).await?;
        let mut threads = records.provider_threads.into_iter();
        let thread = threads.find(|thread| {
            thread.id == *target.provider_thread_id
                && thread.provider_session_id.as_ref() == Some(target.session_id)
        });
        let mut turns = records.provider_turns.into_iter();
        let turn = turns.find(|turn| {
            turn.id == *target.turn_id && turn.provider_thread_id == *target.provider_thread_id
        });
        match (thread, turn) {
            (Some(provider_thread), Some(turn)) => Ok(Loaded {
                provider_thread,
                turn,
            }),
            _ => Err(cause(
                "The recorded provider execution target is no longer valid.",
            )),
        }
    }

    pub async fn turn_records(
        &self,
        target: &Target<'_>,
        attempt: Option<&RunAttemptId>,
    ) -> Result<ThreadRecords, Cause> {
        let fields = [
            RecordField::ProviderThreads,
            RecordField::ProviderTurns,
            RecordField::Attempts,
        ];
        let filter = RecordFilter {
            provider_thread_ids: Some(vec![target.provider_thread_id.clone()]),
            provider_turn_ids: Some(vec![target.turn_id.clone()]),
            attempt_ids: Some(attempt.into_iter().cloned().collect()),
            ..RecordFilter::default()
        };
        let reads = self.reads.get();
        let records = reads.thread_records(target.thread_id, &fields, filter);
        records.await.map_err(cause)
    }

    /// Stops a turn. The run ends through the agent's own last events, or, when
    /// none come, through the command the caller sends next.
    pub async fn interrupt(&self, target: &Target<'_>) -> Result<(), ControlError> {
        let failed = |error| target.error("interrupt", error);
        let Loaded {
            provider_thread,
            turn,
        } = self.load(target).await.map_err(failed)?;
        let running = turn.status == TurnStatus::Running;
        let Some(session) = self.sessions.get().get(target.session_id).await else {
            if running {
                let (session, turn) = (target.session_id.as_str(), turn.id.as_str());
                tracing::warn!(
                    session,
                    turn,
                    "no live session has the turn to stop; it counts as stopped"
                );
            }
            return Ok(());
        };
        // Also for a turn that ended: only the agent knows whether it still
        // works in the background.
        let interrupted = session.interrupt_turn(InterruptTurn {
            provider_thread,
            provider_turn_id: turn.id,
            request_runtime_restart: true,
        });
        interrupted.await.map_err(|error| ControlError {
            why: match error {
                AdapterError::InterruptTimeout { .. } => Why::Unresponsive,
                _ => Why::Other,
            },
            ..failed(cause(error))
        })?;
        if running {
            // The agent's last events end the run with what it still said. Only
            // without them the caller's command does.
            let clock = &self.env.get().clock;
            let ended = self.ended(target, turn.run_attempt_id.as_ref());
            if let Some(ended) = talia_prims::timeout(&**clock, CONFIRMATION, ended).await {
                ended.map_err(failed)?;
            }
        }
        Ok(())
    }

    /// Resolves when neither the turn nor its attempt is running.
    async fn ended(
        &self,
        target: &Target<'_>,
        attempt: Option<&RunAttemptId>,
    ) -> Result<(), Cause> {
        let sink = self.sink.get();
        let sequence = sink.latest_sequence(Some(target.thread_id)).await;
        let mut events = sink.subscribe(Subscription {
            thread_id: Some(target.thread_id.clone()),
            after_sequence: sequence.map_err(cause)?,
            ..Subscription::default()
        });
        loop {
            let records = self.turn_records(target, attempt).await?;
            let turn_runs = records
                .provider_turns
                .iter()
                .any(|turn| turn.id == *target.turn_id && turn.status == TurnStatus::Running);
            let attempt_runs = records
                .attempts
                .iter()
                .any(|a| Some(&a.id) == attempt && a.status == AttemptStatus::Running);
            if !turn_runs && !attempt_runs {
                return Ok(());
            }
            loop {
                let Some(event) = events.next().await else {
                    return Ok(());
                };
                if matches!(
                    event.map_err(cause)?.event.body,
                    EventBody::ProviderTurnUpdated(_) | EventBody::RunAttemptUpdated(_)
                ) {
                    break;
                }
            }
        }
    }

    /// Stops one of the agent's own subagents. `None` when the agent does not
    /// say how it ended.
    pub async fn stop_subagent(
        &self,
        target: &Target<'_>,
        subagent: &SubagentTarget,
        requested_at: Timestamp,
    ) -> Result<Option<SubagentOutcome>, ControlError> {
        let failed = |error| target.error("interrupt", error);
        let loaded = self.load(target).await.map_err(failed)?;
        let session: Option<Arc<dyn SessionRuntime>> =
            self.sessions.get().get(target.session_id).await;
        let Some(session) = session else {
            return Err(failed(cause(
                "No live provider session can confirm this subagent's outcome.",
            )));
        };
        if !session.features().stop_subagent {
            return Err(failed(cause(
                "The provider does not support stopping a native subagent.",
            )));
        }
        let stopped = session.stop_subagent(StopSubagent {
            provider_thread: loaded.provider_thread,
            native_task_id: subagent.native_task_id.clone(),
            requested_at: Some(requested_at),
        });
        stopped.await.map_err(|error| failed(cause(error)))
    }
}
