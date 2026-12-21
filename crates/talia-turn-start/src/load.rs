//! Which native thread the turn runs in (`loadProviderThread`,
//! `ProviderTurnStartService.ts:2426-2960`).

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2ContextHandoffDeliveryStatus, OrchestrationV2ContextHandoffStrategy,
    OrchestrationV2ProviderThreadStatus as Status, OrchestrationV2ThreadHistoryOrigin,
};
use talia_kernel::cause;
use talia_model::*;
use talia_provider::*;

use crate::records;
use crate::settle::Ending;
use crate::starter::{Halt, Start};

const LOAD_FAILURE: &str = "provider-thread-load-failure";
const LOAD_TITLE: &str = "Provider turn failed to start";

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Unusable(&'static str);

impl Start {
    /// The native thread as the session has it now, and whether it is a new
    /// one that replaces a lost one.
    pub async fn load_thread(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
        opens_fresh: bool,
    ) -> Result<(ProviderThread, bool), Halt> {
        let stored = &self.provider_thread;
        if stored.native_thread_ref.is_none() {
            // The stored thread goes along, so that the adapter takes its id.
            let loaded = self.ensure(session, policy, stored.clone(), false).await;
            return Ok((self.loaded(loaded).await?, false));
        }
        let error = match self.resume(session, policy).await {
            Ok(thread) => return Ok((thread, false)),
            Err(error) => error,
        };
        self.still_starting().await?;
        // Another client still writes to the native thread, or the agent may
        // have resumed it: a new session would split the conversation.
        let busy = matches!(error, AdapterError::ThreadInUse { .. });
        if busy || find_cause::<OutcomeUnknown>(&error).is_some() {
            return Err(self.load_failed(error).await);
        }
        if self.has_history() {
            // Upstream hands a new session a summary of the thread.
            if self.will_retry && find_cause::<Unusable>(&error).is_none() {
                return Err(error.into());
            }
            tracing::warn!(run = self.run().id.as_str(), %error, "the agent lost this conversation");
            let text = "The agent could not load this thread's earlier conversation, and this server cannot move it to a new session yet. Start a new thread to continue.";
            let ending = Ending::message(LOAD_FAILURE, LOAD_TITLE, text, stored);
            return Err(self.settle(ending).await);
        }
        let run = self.run().id.as_str();
        tracing::warn!(run, %error, "the agent lost its session; the turn starts in a new one");
        self.abandon(session).await?;
        let sessions = self.sessions();
        let (session_id, thread_id) = (&self.session_id, &self.thread().id);
        sessions
            .forget_loaded_thread(session_id, thread_id, stored)
            .await;
        // A session that never loaded the broken thread has nothing to replace.
        let replacement = self.without_native_thread();
        let replacement = self
            .ensure(session, policy, replacement, !opens_fresh)
            .await;
        let replacement = self.loaded(replacement).await?;
        if records::native_id(&replacement).is_some()
            && replacement
                .native_thread_ref
                .as_ref()
                .map(|native| &native.driver)
                == stored
                    .native_thread_ref
                    .as_ref()
                    .map(|native| &native.driver)
            && records::native_id(&replacement) == records::native_id(stored)
        {
            // Forgotten, or the next turn would not try to load it again.
            sessions
                .forget_loaded_thread(session_id, thread_id, &replacement)
                .await;
            let error = AdapterError::Protocol {
                driver: session.driver().clone(),
                detail: "the provider returned its existing session when asked for a fresh one, so the conversation context could not be moved to a new session".into(),
                reason: None,
                payload: None,
                cause: None,
            };
            let ending = Ending::error(LOAD_FAILURE, LOAD_TITLE, &error, stored);
            return Err(self.settle(ending).await);
        }
        Ok((replacement, true))
    }

    /// Loads the stored native thread, or says why it cannot be used.
    async fn resume(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
    ) -> Result<ProviderThread, AdapterError> {
        let (records, run, stored) = (self.records(), self.run(), &self.provider_thread);
        let native = records::native_id(stored);
        let delivery_uncertain = records.context_handoffs.iter().any(|handoff| {
            let delivery = handoff.delivery.as_ref().and_then(Option::as_ref);
            handoff.to_provider_thread_id == stored.id
                && delivery.is_some_and(|delivery| {
                    Some(delivery.native_thread_id.as_str()) == native
                        && delivery.status == OrchestrationV2ContextHandoffDeliveryStatus::Pending
                })
        });
        let checkpointing = &session.provider_session().capabilities.checkpointing;
        let unusable = if delivery_uncertain {
            Some("Uncertain native history injection")
        } else if !checkpointing.provider_can_rollback_conversation
            && records::native_session_misses_kept_turns(records, stored, run)
        {
            Some("Native session holds none of the kept conversation")
        } else {
            None
        };
        if let Some(why) = unusable {
            return Err(self.turn_start_error(session, cause(Unusable(why))));
        }
        let imported = self.thread().history_origin.flatten()
            == Some(OrchestrationV2ThreadHistoryOrigin::V1Import)
            && !records
                .provider_turns
                .iter()
                .any(|turn| turn.provider_thread_id == stored.id && records::is_delivered(turn))
            && !records.context_handoffs.iter().any(|handoff| {
                handoff.to_provider_thread_id == stored.id
                    && handoff.strategy == OrchestrationV2ContextHandoffStrategy::ManualContext
            });
        let continues = run.restart_continuation_of_run_id.clone().flatten();
        let resumed = session.resume_thread(ResumeThread {
            provider_thread: stored.clone(),
            thread_id: Some(self.thread().id.clone()),
            model_selection: Some(run.model_selection.clone()),
            runtime_policy: Some(policy.clone()),
            imported_native_session: imported,
            restart_continuation_run: continues.map(|_| run.id.clone()),
        });
        resumed.await
    }

    pub fn without_native_thread(&self) -> ProviderThread {
        let mut thread = self.provider_thread.clone();
        thread.native_thread_ref = None;
        thread
    }

    pub async fn ensure(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
        existing: ProviderThread,
        force_new: bool,
    ) -> Result<ProviderThread, AdapterError> {
        let ensured = session.ensure_thread(EnsureThread {
            thread_id: self.thread().id.clone(),
            title: Some(self.thread().title.to_string()),
            model_selection: self.run().model_selection.clone(),
            runtime_policy: policy.clone(),
            provider_session_id: Some(self.session_id.clone()),
            existing: Some(existing),
            force_new,
        });
        ensured.await
    }

    /// Whether the thread holds a conversation that a new native session would
    /// have to be told. In doubt it does.
    pub fn has_history(&self) -> bool {
        let (records, run) = (self.records(), self.run());
        let boundary = records::context_boundary(&records.runs, &records.turn_items);
        let kept = records.runs.iter().any(|source| {
            source.ordinal >= boundary
                && source.ordinal < run.ordinal
                && source.status != RunStatus::RolledBack
        });
        kept || self.context.omitted_completed_runs
            || (boundary == 0
                && (self.thread().forked_from.is_some()
                    || self.thread().history_origin.flatten().is_some()))
    }

    async fn loaded(
        &self,
        loaded: Result<ProviderThread, AdapterError>,
    ) -> Result<ProviderThread, Halt> {
        match loaded {
            Ok(thread) => Ok(thread),
            Err(error) => Err(self.load_failed(error).await),
        }
    }

    async fn load_failed(&self, error: AdapterError) -> Halt {
        // A request that was never answered may have been acted on.
        if self.will_retry && find_cause::<OutcomeUnknown>(&error).is_none() {
            return error.into();
        }
        let thread = &self.provider_thread;
        self.settle(Ending::error(LOAD_FAILURE, LOAD_TITLE, &error, thread))
            .await
    }

    /// Until a replacement starts, a retry must not use the lost session.
    async fn abandon(&self, session: &Arc<dyn SessionRuntime>) -> Result<(), Halt> {
        if self.provider_thread.status == Status::Error {
            return Ok(());
        }
        let now = self.env().now();
        let mut thread = self.provider_thread.clone();
        thread.status = Status::Error;
        thread.updated_at = now;
        let instance = thread.provider_instance_id.clone();
        let mut draft = self.draft(now, EventBody::ProviderThreadUpdated(Box::new(thread)));
        draft.provider_instance_id = Some(instance);
        draft.driver = Some(session.driver().clone());
        self.write_starting(vec![draft.with_id(self.env().event_id())])
            .await
    }
}
