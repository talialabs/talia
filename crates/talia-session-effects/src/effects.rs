//! The outbox effects (`EffectWorker.ts:197-560`).

use std::error::Error;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use talia_contracts::{
    OrchestrationV2RuntimeRequestResponseCapability as ResponseCapability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
};
use talia_kernel::{
    Cause, DispatchOptions, EffectError, EffectHandler, EffectRequest, PendingEffect, RecordFilter,
    cause,
};
use talia_model::*;
use talia_provider::RequestResponse;
use tokio_util::sync::CancellationToken;

use crate::Services;
use crate::control::{ControlError, Target, Why};

/// Handles every effect type of this crate.
pub struct Effects {
    pub(crate) services: Services,
}

impl Effects {
    pub const TYPES: &'static [&'static str] = &[
        "provider-turn.interrupt",
        "provider-turn.steer",
        "provider-session.detach",
        "provider-session.apply-model-selection",
        "provider-session.apply-thread-title",
        "runtime-request.respond",
    ];

    pub fn new(services: Services) -> Self {
        Self { services }
    }

    async fn run(&self, effect: &PendingEffect, will_retry: bool) -> Result<(), Cause> {
        match &effect.request {
            EffectRequest::TurnInterrupt { .. } => self.interrupt(effect).await,
            EffectRequest::TurnSteer { .. } => self.steer(effect).await,
            EffectRequest::SessionDetach { handoff_run_id, .. } => match handoff_run_id {
                None => self.services.detach(effect).await,
                Some(run) => self.services.detach_for_run(effect, run).await,
            },
            EffectRequest::RequestRespond { .. } => self.respond(effect, will_retry).await,
            EffectRequest::ApplyModelSelection {
                provider_session_id: session,
                provider_thread_id: provider_thread,
                model_selection: selection,
            } => {
                let thread = &effect.thread_id;
                let services = &self.services;
                services
                    .apply_model_selection(thread, session, provider_thread, selection)
                    .await
            }
            EffectRequest::ApplyThreadTitle { title } => {
                let services = &self.services;
                services.apply_thread_title(&effect.thread_id, title).await
            }
            other => Err(cause(format!("{} is not handled here", other.kind()))),
        }
    }

    pub(crate) async fn dispatch(&self, command: impl Into<Command>) -> Result<(), Cause> {
        let dispatcher = self.services.dispatcher.get();
        let dispatched = dispatcher.dispatch(command.into(), DispatchOptions::default());
        dispatched.await.map(drop).map_err(cause)
    }

    async fn interrupt(&self, effect: &PendingEffect) -> Result<(), Cause> {
        let EffectRequest::TurnInterrupt {
            provider_session_id,
            provider_thread_id,
            provider_turn_id,
            subagent,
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
        let stopped = if let Some(subagent) = subagent {
            let reads = self.services.reads.get();
            let requested_at = reads.effect_created_at(&effect.id).await.map_err(cause)?;
            let services = &self.services;
            let outcome = services
                .stop_subagent(&target, subagent, requested_at)
                .await;
            let Some(outcome) = outcome.map_err(cause)? else {
                return Ok(());
            };
            Some(SubagentStopped {
                id: subagent.id.clone(),
                stopped_at: requested_at,
                outcome: json!({
                    "status": outcome.status,
                    "completedAt": outcome.completed_at,
                    "result": outcome.result,
                }),
            })
        } else {
            match self.services.interrupt(&target).await {
                Ok(()) => {}
                // Ending the run here could leave the agent working unseen. The
                // user decides, with Force stop.
                Err(error) if error.why == Why::Unresponsive => {
                    let unresponsive = InternalCommand::ThreadInterruptUnresponsive {
                        command_id: follow_up(&effect.id, "unresponsive")?,
                        thread_id: effect.thread_id.clone(),
                        provider_thread_id: provider_thread_id.clone(),
                        provider_turn_id: provider_turn_id.clone(),
                    };
                    return self.dispatch(unresponsive).await;
                }
                Err(error) if is_already_over(&error) => {}
                Err(error) => return Err(cause(error)),
            }
            None
        };
        // Ends the run if the agent's events have not, and with it what still
        // ran in the background.
        let settle = InternalCommand::ThreadBackgroundWorkSettle {
            command_id: follow_up(&effect.id, "background-work-settled")?,
            thread_id: effect.thread_id.clone(),
            provider_thread_id: provider_thread_id.clone(),
            provider_turn_id: provider_turn_id.clone(),
            reason: None,
            subagent: stopped,
        };
        self.dispatch(settle).await
    }

    async fn respond(&self, effect: &PendingEffect, will_retry: bool) -> Result<(), Cause> {
        let Err(error) = self.deliver_answer(effect).await else {
            return Ok(());
        };
        if let EffectRequest::RequestRespond { request_id, .. } = &effect.request
            && !will_retry
        {
            // The question is shown as answered, so the user must be told.
            let recorded = async {
                self.dispatch(InternalCommand::RuntimeRequestDeliveryFail {
                    command_id: follow_up(effect.command_id.as_str(), "delivery-failed")?,
                    thread_id: effect.thread_id.clone(),
                    request_id: request_id.clone(),
                })
                .await
            };
            if let Err(error) = recorded.await {
                let id = &effect.id;
                tracing::warn!(id, %error, "could not record that an answer was not delivered");
            }
        }
        Err(cause(error))
    }

    /// `RuntimeRequestService.respond`
    async fn deliver_answer(&self, effect: &PendingEffect) -> Result<(), RespondError> {
        let EffectRequest::RequestRespond {
            provider_session_id: session,
            request_id,
            decision,
            feedback,
            answers,
        } = &effect.request
        else {
            return Ok(());
        };
        let thread = &effect.thread_id;
        let unexpected = |cause| RespondError::Unexpected {
            request: request_id.clone(),
            thread: thread.clone(),
            session: session.clone(),
            cause,
        };
        let reads = self.services.reads.get();
        let fields = [RecordField::RuntimeRequests];
        let records = reads.thread_records(thread, &fields, RecordFilter::default());
        let records = records.await.map_err(|error| unexpected(cause(error)))?;
        let mut requests = records.runtime_requests.into_iter();
        let Some(request) = requests.find(|request| request.id == *request_id) else {
            return Err(RespondError::Missing {
                request: request_id.clone(),
                thread: thread.clone(),
            });
        };
        // The command stores the answer before this runs.
        if request.status != RequestStatus::Resolved {
            return Err(RespondError::NotReady {
                request: request_id.clone(),
                thread: thread.clone(),
            });
        }
        if !matches!(
            &request.response_capability,
            ResponseCapability::Live(live) if live.provider_session_id == *session
        ) {
            return Err(RespondError::NotResumable {
                request: request_id.clone(),
                thread: thread.clone(),
                session: session.clone(),
            });
        }
        let Some(live) = self.services.sessions.get().get(session).await else {
            return Err(RespondError::SessionNotActive {
                request: request_id.clone(),
                thread: thread.clone(),
                session: session.clone(),
            });
        };
        let responded = live.respond_to_request(RequestResponse {
            request_id: request_id.clone(),
            decision: *decision,
            feedback: feedback.clone(),
            answers: answers.clone(),
        });
        responded.await.map_err(|error| unexpected(cause(error)))
    }
}

#[async_trait]
impl EffectHandler for Effects {
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        // Dropping it is safe: a command that is already being decided goes on
        // without its caller.
        let done = cancelled.run_until_cancelled(self.run(effect, will_retry));
        done.await.unwrap_or(Ok(())).map_err(|error| EffectError {
            message: format!("{} failed.", effect.request.kind()),
            retry: true,
            cause: Some(error),
        })
    }
}

/// `RuntimeRequestResponseExecutionError`
#[derive(Clone, Debug, thiserror::Error)]
enum RespondError {
    #[error("Runtime request {request} no longer exists on thread {thread}.")]
    Missing {
        request: RuntimeRequestId,
        thread: ThreadId,
    },
    #[error("Runtime request {request} on thread {thread} is not ready for response execution.")]
    NotReady {
        request: RuntimeRequestId,
        thread: ThreadId,
    },
    #[error(
        "Runtime request {request} on thread {thread} is not resumable on provider session {session}."
    )]
    NotResumable {
        request: RuntimeRequestId,
        thread: ThreadId,
        session: ProviderSessionId,
    },
    #[error(
        "Provider session {session} is not active for runtime request {request} on thread {thread}."
    )]
    SessionNotActive {
        request: RuntimeRequestId,
        thread: ThreadId,
        session: ProviderSessionId,
    },
    #[error(
        "Failed to respond to runtime request {request} on thread {thread} via provider session {session}."
    )]
    Unexpected {
        request: RuntimeRequestId,
        thread: ThreadId,
        session: ProviderSessionId,
        #[source]
        cause: Cause,
    },
}

/// The id of a command an effect sends. The same on every attempt, so that a
/// repeated effect does not do it twice.
fn follow_up(of: &str, what: &str) -> Result<CommandId, Cause> {
    CommandId::new(format!("{of}:{what}")).map_err(cause)
}

/// `isNonRetryableProviderTurnControlFailure`: the agent says that there is
/// nothing left to stop.
fn is_already_over(error: &ControlError) -> bool {
    let mut next: Option<&dyn Error> = Some(error);
    while let Some(error) = next {
        let text = error.to_string().to_ascii_lowercase();
        if [
            "is not active",
            "hard teardown is already in progress",
            "treating as already interrupted",
            "treating as already stopped",
        ]
        .iter()
        .any(|sign| text.contains(sign))
        {
            return true;
        }
        next = error.source();
    }
    false
}

/// Every effect type of [`Effects`] with the one handler.
pub fn handlers(services: Services) -> impl Iterator<Item = (&'static str, Arc<Effects>)> {
    let effects = Arc::new(Effects::new(services));
    let types = Effects::TYPES.iter();
    types.map(move |kind| (*kind, Arc::clone(&effects)))
}
