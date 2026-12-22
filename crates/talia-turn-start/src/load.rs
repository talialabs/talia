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

use crate::delivery::{Parcel, Prompt};
use crate::handoff::{Earlier, delivery};
use crate::records;
use crate::settle::Ending;
use crate::starter::{Halt, Start};

const LOAD_FAILURE: &str = "provider-thread-load-failure";
const LOAD_TITLE: &str = "Provider turn failed to start";

const BACKGROUND_WORK: &str = "The target provider still has background work running. Wait for it to finish or stop it before retrying the handoff.";

/// The native thread of a turn.
pub(crate) struct Loaded {
    pub thread: ProviderThread,
    /// It is a new session with a summary; it does not move again.
    pub moved: bool,
    pub earlier: Earlier,
    /// Shows the move to the user.
    pub item: Option<TurnItem>,
}

impl Loaded {
    fn same(thread: ProviderThread, earlier: Earlier) -> Self {
        Self {
            thread,
            moved: false,
            earlier,
            item: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Unusable(&'static str);

impl Start {
    /// The native thread as the session has it now, and what it must be told.
    pub async fn load_thread(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
        prompt: &Prompt,
        opens_fresh: bool,
    ) -> Result<Loaded, Halt> {
        let stored = &self.provider_thread;
        if stored.native_thread_ref.is_none() {
            // The stored thread goes along, so that the adapter takes its id.
            let loaded = self.ensure(session, policy, stored.clone(), false).await;
            let loaded = self.loaded(loaded).await?;
            self.still_starting().await?;
            let handoffs = self.carried.clone();
            let earlier = self.earlier(&loaded, handoffs, false, prompt).await?;
            return Ok(Loaded::same(loaded, earlier));
        }
        let error = match self.resume(session, policy).await {
            Ok((loaded, true)) => return self.summarised(loaded, prompt).await,
            Ok((loaded, false)) => {
                let handoffs = self.carried.clone();
                let earlier = self.earlier(&loaded, handoffs, false, prompt).await?;
                let fits = self.fits(&earlier, records::native_id(&loaded), prompt);
                if fits || !self.fits_fresh(&loaded, prompt).await? {
                    // Without room anywhere the prompt fails and says so.
                    return Ok(Loaded::same(loaded, earlier));
                }
                if session.has_background_work(Some(&loaded)).await {
                    let error = KnownFailure(BACKGROUND_WORK.into());
                    let error = self.turn_start_error(session, cause(error));
                    return Err(self.load_failed(error).await);
                }
                let error = Unusable("The missed messages do not fit into the native session");
                self.turn_start_error(session, cause(error))
            }
            Err(error) => error,
        };
        self.still_starting().await?;
        // Another client still writes to the native thread, or the agent may
        // have resumed it: a new session would split the conversation.
        let busy = matches!(error, AdapterError::ThreadInUse { .. });
        if busy || find_cause::<OutcomeUnknown>(&error).is_some() {
            return Err(self.load_failed(error).await);
        }
        if self.inherits_history() {
            if self.will_retry && find_cause::<Unusable>(&error).is_none() {
                return Err(error.into());
            }
            tracing::warn!(run = self.run().id.as_str(), %error, "the agent lost this conversation");
            let text = "The agent could not load this fork's earlier conversation, and this server cannot move it to a new session yet. Start a new thread to continue.";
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
        self.summarised(replacement, prompt).await
    }

    /// The turn runs in a session that is told the whole conversation.
    async fn summarised(&self, thread: ProviderThread, prompt: &Prompt) -> Result<Loaded, Halt> {
        let recovery = self.recovery().await?;
        match recovery {
            Some(recovery) => self.write_starting(recovery.events(self)).await?,
            None => self.still_starting().await?,
        }
        let handoffs = self.with_recovery(recovery);
        Ok(Loaded {
            earlier: self.earlier(&thread, handoffs, true, prompt).await?,
            item: recovery.map(|recovery| recovery.item.clone()),
            moved: true,
            thread,
        })
    }

    fn fits(&self, earlier: &Earlier, native: Option<&str>, prompt: &Prompt) -> bool {
        prompt.slash_command
            || Parcel::pack(earlier, native, &self.thread().id, &self.run().id).is_ok()
    }

    /// Whether a new session would have room for the whole conversation.
    async fn fits_fresh(&self, loaded: &ProviderThread, prompt: &Prompt) -> Result<bool, Halt> {
        if self.inherits_history() {
            return Ok(false);
        }
        let mut fresh = loaded.clone();
        fresh.native_thread_ref = None;
        let handoffs = self.with_recovery(self.recovery().await?);
        let earlier = self.earlier(&fresh, handoffs, true, prompt).await?;
        Ok(self.fits(&earlier, None, prompt))
    }

    /// Loads the stored native thread, or says why it cannot be used. `true`
    /// when a rollback left it empty, so that it must be told what was kept.
    async fn resume(
        &self,
        session: &Arc<dyn SessionRuntime>,
        policy: &RuntimePolicy,
    ) -> Result<(ProviderThread, bool), AdapterError> {
        let (records, run, stored) = (self.records(), self.run(), &self.provider_thread);
        let native = records::native_id(stored);
        let delivery_uncertain = records.context_handoffs.iter().any(|handoff| {
            handoff.to_provider_thread_id == stored.id
                && delivery(handoff).is_some_and(|delivery| {
                    Some(delivery.native_thread_id.as_str()) == native
                        && delivery.status == OrchestrationV2ContextHandoffDeliveryStatus::Pending
                })
        });
        let checkpointing = &session.provider_session().capabilities.checkpointing;
        let emptied = self.rewound.handoff.is_none()
            && !checkpointing.provider_can_rollback_conversation
            && records::native_session_misses_kept_turns(records, stored, run);
        // Until something was sent to it, the emptied session takes a summary.
        let prompted = records.attempts.iter().any(|attempt| {
            let id = attempt.native_thread_id.as_ref().and_then(Option::as_ref);
            id.map(String::as_str) == native
        }) || records.context_handoffs.iter().any(|handoff| {
            delivery(handoff).map(|delivery| delivery.native_thread_id.as_str()) == native
        });
        let unusable = if delivery_uncertain {
            Some("Uncertain native history injection")
        } else if emptied && prompted {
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
        Ok((resumed.await?, emptied))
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

    /// Whether the conversation starts in another thread, whose part no summary
    /// here has.
    pub fn inherits_history(&self) -> bool {
        let records = self.records();
        self.thread().forked_from.is_some()
            && records::context_boundary(&records.runs, &records.turn_items) == 0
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
