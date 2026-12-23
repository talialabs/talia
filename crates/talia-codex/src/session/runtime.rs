//! The session as its callers see it (`ProviderAdapterV2SessionRuntime`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_model::*;
use talia_provider::*;

use super::failure::cause;
use super::{Failed, Shared, native_id};
use crate::adapter::driver;

pub(super) struct CodexSession(Arc<Shared>);

impl CodexSession {
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self(shared)
    }

    pub(super) fn shared(&self) -> &Arc<Shared> {
        &self.0
    }
}

impl Drop for CodexSession {
    fn drop(&mut self) {
        self.0.end();
        let client = self.0.client.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { client.close().await });
        }
    }
}

fn not_unloaded(thread: &ProviderThread, error: Failed) -> AdapterError {
    AdapterError::Protocol {
        driver: driver(),
        detail: format!(
            "Failed to unload Codex thread for provider thread {}",
            thread.id
        ),
        reason: None,
        payload: None,
        cause: Some(cause(error)),
    }
}

#[async_trait]
impl SessionRuntime for CodexSession {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.adapter.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.adapter.driver
    }

    fn mcp_apps(&self) -> Option<&dyn McpApps> {
        Some(self)
    }

    fn mcp_sign_in(&self) -> Option<&dyn McpSignIn> {
        Some(self)
    }

    fn provider_session(&self) -> &ProviderSession {
        &self.0.session
    }

    fn shown_session(&self) -> ProviderSession {
        self.0.lock().events.startup.session()
    }

    /// `canReuseCodexContextUsage`: another reasoning effort keeps the tokenizer
    /// and the window; any other change needs what the new model reports.
    fn can_reuse_context_usage(&self, previous: &ModelSelection, next: &ModelSelection) -> bool {
        let without_effort = |selection: &ModelSelection| {
            let mut selection = selection.clone();
            if let Some(options) = &mut selection.options {
                options.retain(|option| option.id.as_str() != "reasoningEffort");
            }
            selection
        };
        talia_rules::model_selections_equal(&without_effort(previous), &without_effort(next))
    }

    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            resume_turn: true,
            compact: true,
            apply_model_selection: true,
            apply_thread_title: true,
            unload_thread: true,
            inject_history: true,
            prefers_message_references: true,
            restart_steer_receipts: self.0.version().tells_read_steers,
            reports_steer_acceptance: true,
            // Commands, terminals and subagents all live in the app-server.
            background_tasks_end_with_process: true,
            ..SessionFeatures::default()
        }
    }

    /// `codexViewedIdlePolicy`
    fn viewed_idle_timeout_ms(&self) -> Option<u64> {
        Some(8 * 60 * 1000)
    }

    async fn viewed_idle_invalidated(&self) {
        self.0.login.replaced.cancelled().await;
    }

    fn is_usage_login_current(&self, retry: Option<(&str, &str)>) -> Option<bool> {
        let logins = &self.0.adapter.logins;
        Some(logins.is_current(&self.0.login, retry))
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let thread = self.0.new_thread(&input).await;
        thread.map_err(|error| AdapterError::EnsureThread {
            driver: driver(),
            thread: input.thread_id,
            cause: Some(cause(error)),
        })
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let resumed = self.0.resume(&input).await;
        resumed.map_err(|error| match error.thread_in_use() {
            Some(detail) => AdapterError::ThreadInUse {
                driver: driver(),
                thread: input.provider_thread.id,
                detail,
            },
            None => AdapterError::ResumeThread {
                driver: driver(),
                session: self.0.session_id.clone(),
                thread: input.provider_thread.id,
                cause: Some(cause(error)),
            },
        })
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        let (thread, run) = (input.thread_id.clone(), input.run_id.clone());
        let provider_thread = input.provider_thread.id.clone();
        let started = self.0.start(input).await;
        started.map_err(|error| AdapterError::TurnStart {
            driver: driver(),
            thread,
            provider_thread,
            run,
            refused_before_prompt: false,
            cause: Some(cause(error)),
        })
    }

    async fn compact_thread(&self, input: StartTurn) -> Result<(), AdapterError> {
        let (thread, run) = (input.thread_id.clone(), input.run_id.clone());
        let provider_thread = input.provider_thread.id.clone();
        let compacted = self.0.compact(input).await;
        compacted.map_err(|error| AdapterError::TurnStart {
            driver: driver(),
            thread,
            provider_thread,
            run,
            refused_before_prompt: false,
            cause: Some(cause(error)),
        })
    }

    async fn inject_history(
        &self,
        thread: &ProviderThread,
        messages: Vec<HistoricalMessage>,
        context: String,
    ) -> Result<bool, AdapterError> {
        let injected = self.0.inject(thread, &messages, &context).await;
        injected.map_err(|error| AdapterError::Protocol {
            driver: driver(),
            detail: "Failed to inject historical context".to_owned(),
            reason: None,
            payload: None,
            cause: Some(cause(error)),
        })
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        let steered = self.0.steer(&input).await;
        steered.map_err(|error: Failed| AdapterError::Steer {
            driver: driver(),
            thread: input.provider_thread.id,
            turn: input.provider_turn_id,
            cause: Some(cause(error)),
        })
    }

    async fn apply_model_selection(
        &self,
        thread: &ProviderThread,
        selection: ModelSelection,
    ) -> Result<(), AdapterError> {
        if let Some(native) = native_id(thread) {
            self.0.apply_tier(native, Some(&selection)).await;
        }
        Ok(())
    }

    async fn apply_thread_title(
        &self,
        thread: &ProviderThread,
        title: String,
    ) -> Result<(), AdapterError> {
        if let Some(native) = native_id(thread) {
            self.0.retitle(native, &title).await;
        }
        Ok(())
    }

    async fn unload_thread(
        &self,
        thread: &ProviderThread,
        await_closed: bool,
    ) -> Result<(), AdapterError> {
        let unloaded = self.0.unload(thread, await_closed).await;
        unloaded.map_err(|error| not_unloaded(thread, error))
    }

    async fn archive_thread(&self, thread: &ProviderThread) -> Result<(), AdapterError> {
        let archived = self.0.archive(thread).await;
        archived.map_err(|error| not_unloaded(thread, error))
    }

    fn is_thread_archived(&self, thread: &ProviderThread) -> bool {
        native_id(thread).is_some_and(|native| self.0.lock().archived.contains(native))
    }

    async fn end_restart_load(&self, thread: &ProviderThread, run: &RunId) {
        if let Some(native) = native_id(thread) {
            self.0.end_load_of(native, run).await;
        }
    }

    fn retry_restart_load(&self, thread: &ProviderThread, run: &RunId, retry: &RunId) {
        if let Some(native) = native_id(thread) {
            self.0.lock().events.goal_load_retried(native, run, retry);
        }
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        match self.0.interrupt(&input).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(AdapterError::InterruptTimeout {
                driver: driver(),
                thread: input.provider_thread.id,
                turn: input.provider_turn_id,
                timeout_ms: 10_000,
            }),
            Err(error) => Err(AdapterError::Interrupt {
                driver: driver(),
                thread: input.provider_thread.id,
                turn: input.provider_turn_id,
                cause: Some(cause(error)),
            }),
        }
    }

    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.0.respond(input)
    }

    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let read = self.0.read(thread).await;
        read.map_err(|error| AdapterError::ReadThreadSnapshot {
            driver: driver(),
            thread: thread.id.clone(),
            cause: Some(cause(error)),
        })
    }

    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        let rolled_back = self.0.roll_back(&input).await;
        rolled_back.map_err(|error| AdapterError::RollbackThread {
            driver: driver(),
            thread: input.provider_thread.id,
            checkpoint: None,
            cause: Some(cause(error)),
        })
    }

    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        let forked = self.0.fork(&input).await;
        forked.map_err(|error| AdapterError::ForkThread {
            driver: driver(),
            thread: input.source.id,
            cause: Some(cause(error)),
        })
    }

    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        let state = self.0.lock();
        match thread {
            None => state.events.is_busy(None),
            Some(thread) => state.events.has_background_work(&thread.id),
        }
    }

    async fn upload_feedback(
        &self,
        thread: &ProviderThread,
        reason: Option<String>,
    ) -> Option<Result<String, AdapterError>> {
        let sent = self.0.upload_feedback(thread, reason).await;
        Some(sent.map_err(|error| AdapterError::Protocol {
            driver: driver(),
            detail: "Failed to upload Codex thread feedback.".to_owned(),
            reason: None,
            payload: None,
            cause: Some(cause(error)),
        }))
    }

    async fn close(&self) {
        self.0.end();
        self.0.client.close().await;
    }

    async fn force_close(&self) {
        self.close().await;
    }
}
