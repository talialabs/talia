//! What the agent is told ahead of the user's words, and the session that
//! puts it there (`makeDeliverySession` and the prompt part of
//! `startWithHandoffs`, `ProviderTurnStartService.ts:899-956, 3284-3398`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use talia_model::*;
use talia_prims::js;
use talia_provider::*;

use crate::controls::Current;
use crate::prompt;

/// The prompt of one run, as the server composed it.
#[derive(Clone, Debug)]
pub(crate) struct Prompt {
    /// The user's words, with the sender and the output schema.
    pub text: String,
    /// Notes of the server; empty when there are none.
    pub context: String,
    /// The provider runs this message as a command.
    pub slash_command: bool,
    /// The turn continues after a restart by being told so, not natively.
    pub continues_with_note: bool,
}

impl Prompt {
    pub fn carries_context(&self) -> bool {
        !self.context.is_empty() || self.continues_with_note
    }

    /// The turn as the agent gets it.
    pub fn apply(&self, mut turn: StartTurn) -> StartTurn {
        if self.continues_with_note {
            turn.restart_continuation_of = None;
        }
        let prompted = !self.context.is_empty();
        if turn.resume && !prompted {
            return turn;
        }
        // A resume with context needs a request, or the agent has nothing to do.
        let request = if turn.resume && self.text.is_empty() {
            prompt::RESUME
        } else {
            &self.text
        };
        let text = if self.slash_command {
            self.text.clone()
        } else {
            prompt::with_context(&self.context, request)
        };
        turn.resume = false;
        turn.inline_context_length =
            (text != self.text).then(|| js::utf16_len(&text) - js::utf16_len(&self.text));
        turn.message.text = text;
        turn
    }
}

/// The session of a run whose first turn carries context.
pub(crate) struct DeliverySession {
    session: Arc<dyn SessionRuntime>,
    prompt: Prompt,
    current: Current,
    pending: AtomicBool,
}

impl DeliverySession {
    pub fn new(session: Arc<dyn SessionRuntime>, prompt: Prompt, current: Current) -> Self {
        Self {
            session,
            prompt,
            current,
            pending: AtomicBool::new(true),
        }
    }

    /// `None` when the run was stopped, so that there is nothing to send.
    async fn outgoing(&self, turn: StartTurn) -> Result<Option<StartTurn>, AdapterError> {
        if !self.pending.swap(false, Ordering::AcqRel) {
            return Ok(Some(turn));
        }
        match self.current.is(&[RunStatus::Running]).await {
            Ok(true) => Ok(Some(self.prompt.apply(turn))),
            Ok(false) => Ok(None),
            Err(error) => Err(AdapterError::TurnStart {
                driver: self.session.driver().clone(),
                thread: turn.thread_id,
                provider_thread: turn.provider_thread.id,
                run: turn.run_id,
                refused_before_prompt: false,
                cause: Some(Arc::new(error)),
            }),
        }
    }
}

#[async_trait]
impl SessionRuntime for DeliverySession {
    fn instance_id(&self) -> &ProviderInstanceId {
        self.session.instance_id()
    }
    fn driver(&self) -> &ProviderDriverKind {
        self.session.driver()
    }
    fn provider_session(&self) -> &ProviderSession {
        self.session.provider_session()
    }
    fn features(&self) -> SessionFeatures {
        let mut features = self.session.features();
        // Context turns the resume into a prompt, which needs no native resume.
        features.resume_turn |=
            !self.prompt.context.is_empty() && self.pending.load(Ordering::Acquire);
        features
    }
    fn idle_timeout_ms(&self) -> Option<u64> {
        self.session.idle_timeout_ms()
    }
    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        self.session.ensure_thread(input).await
    }
    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        self.session.resume_thread(input).await
    }
    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        match self.outgoing(input).await? {
            Some(turn) => self.session.start_turn(turn).await,
            None => Ok(()),
        }
    }
    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        self.session.steer_turn(input).await
    }
    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.session.interrupt_turn(input).await
    }
    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.session.respond_to_request(input).await
    }
    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        self.session.read_thread_snapshot(thread).await
    }
    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        self.session.rollback_thread(input).await
    }
    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        self.session.fork_thread(input).await
    }
    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        self.session.has_background_work(thread).await
    }
    async fn compact_thread(&self, input: StartTurn) -> Result<(), AdapterError> {
        match self.outgoing(input).await? {
            Some(turn) => self.session.compact_thread(turn).await,
            None => Ok(()),
        }
    }
    async fn inject_history(
        &self,
        thread: &ProviderThread,
        messages: Vec<HistoricalMessage>,
        context: String,
    ) -> Result<bool, AdapterError> {
        self.session.inject_history(thread, messages, context).await
    }
    async fn apply_model_selection(
        &self,
        thread: &ProviderThread,
        selection: ModelSelection,
    ) -> Result<(), AdapterError> {
        self.session.apply_model_selection(thread, selection).await
    }
    async fn apply_thread_title(
        &self,
        thread: &ProviderThread,
        title: String,
    ) -> Result<(), AdapterError> {
        self.session.apply_thread_title(thread, title).await
    }
    async fn stop_task(
        &self,
        thread: &ProviderThread,
        task_id: String,
    ) -> Result<(), AdapterError> {
        self.session.stop_task(thread, task_id).await
    }
    async fn stop_subagent(
        &self,
        input: StopSubagent,
    ) -> Result<Option<SubagentOutcome>, AdapterError> {
        self.session.stop_subagent(input).await
    }
    async fn unload_thread(
        &self,
        thread: &ProviderThread,
        await_closed: bool,
    ) -> Result<(), AdapterError> {
        self.session.unload_thread(thread, await_closed).await
    }
    async fn close(&self) {
        self.session.close().await;
    }
}
