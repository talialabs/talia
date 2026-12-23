//! A finished child gives up its agent's process, which would otherwise stay
//! until it is idle for long (`releaseFinishedDelegateSessions`,
//! `Orchestrator.ts:17651`).

use talia_contracts::OrchestrationV2ProviderSessionDetached as Detached;
use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_kernel::{CommandCommit, DispatchError, EffectRequest, PendingEffect, RecordFilter};
use talia_model::*;

use crate::Delegation;
use crate::complete::child_controls;
use crate::progress::{self, State};
use crate::support::{Scope, projection};

const REASON: &str = "Delegated task finished.";

impl Delegation {
    /// The caller holds the parent's lock. The child's orders this after a
    /// follow-up that started a run meanwhile.
    pub(crate) async fn release_sessions(&self, child_id: &ThreadId, result_run: &RunId) {
        let dispatcher = self.services().dispatcher.get();
        let _lock = dispatcher.lock_thread(child_id).await;
        if let Err(error) = self.release(child_id, result_run).await {
            tracing::warn!(
                thread_id = %child_id,
                error = &error as &dyn std::error::Error,
                "failed to release the session of a finished delegated task"
            );
        }
    }

    async fn release(&self, child_id: &ThreadId, result_run: &RunId) -> Result<(), DispatchError> {
        let records = self.records();
        let controls = child_controls(&records, child_id).await?;
        // Background tasks nobody waits for allow a result but die with the
        // process; its idle timer waits for them.
        let mut threads = controls.provider_threads.iter();
        if progress::progress(&controls, false).state != State::ResultAvailable
            || threads.any(|thread| !thread.pending_background_tasks.is_empty())
        {
            return Ok(());
        }
        let fields = [RecordField::ProviderSessions];
        let found = { records.of(child_id, &fields, RecordFilter::default()) }.await?;
        for session in &found.provider_sessions {
            // Shared processes unload their threads themselves.
            let is_shared =
                { &session.capabilities.sessions }.supports_multiple_provider_threads_per_session;
            let is_over = matches!(
                session.status,
                SessionStatus::Stopped | SessionStatus::Error
            );
            if is_shared || is_over || self.is_busy(session).await {
                continue;
            }
            // A follow-up needs this process for its copy of the session. Idle
            // expiry still applies.
            let thread = found.thread.active_provider_thread_id.as_ref();
            let compactions = self.services().compactions.get();
            if compactions.is_some_and(|held| held.for_follow_up(&session.id, thread)) {
                continue;
            }
            self.detach(child_id, session, result_run).await?;
        }
        Ok(())
    }

    /// A native subagent that its agent resumed on its own is in no list; closing
    /// the process would end it in the middle of its turn.
    async fn is_busy(&self, session: &ProviderSession) -> bool {
        let Some(sessions) = self.services().sessions.get() else {
            return false;
        };
        match sessions.get(&session.id).await {
            Some(session) => session.has_background_work(None).await,
            None => false,
        }
    }

    /// `provider-session.detach`, stored under the lock this holds.
    async fn detach(
        &self,
        child_id: &ThreadId,
        session: &ProviderSession,
        result_run: &RunId,
    ) -> Result<(), DispatchError> {
        let env = self.services().env.get();
        let now = env.now();
        let id = format!(
            "command:system:delegated-task-release:{result_run}:{}",
            session.id
        );
        let command_id = CommandId::new(id).expect("the id has a prefix");
        let mut scope = Scope::new(child_id, now);
        scope.driver = Some(session.driver.clone());
        scope.instance = Some(session.provider_instance_id.clone());
        let detached = EventBody::ProviderSessionDetached(Box::new(Detached {
            provider_session_id: session.id.clone(),
            detached_at: now,
            reason: Some(Some(REASON.to_owned())),
        }));
        let effect = PendingEffect {
            id: format!("effect:{command_id}:provider-session.detach:{}", session.id),
            command_id: command_id.clone(),
            thread_id: child_id.clone(),
            request: EffectRequest::SessionDetach {
                provider_session_id: session.id.clone(),
                detail: Some(REASON.to_owned()),
                revoke_mcp_credential: None,
                handoff_provider_thread: None,
                handoff_run_id: None,
            },
            available_at: None,
        };
        let commit = CommandCommit {
            command_id,
            thread_id: child_id.clone(),
            command_type: "provider-session.detach",
            accepted_at: now,
            events: vec![scope.draft(detached).with_id(env.event_id())],
            effects: vec![effect],
            cancel_effects: None,
            delegated_completion_only_run: None,
        };
        let committed = self.services().sink.get().commit_command(commit).await;
        committed
            .map(drop)
            .map_err(|error| projection(child_id, error))
    }
}
