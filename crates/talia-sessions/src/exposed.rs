//! The session as its users see it: the adapter's, with the thread attached,
//! its turns counted, and a limit on how long a Stop may take
//! (`decorateRuntime`, `ProviderSessionManager.ts:2888-3231`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use talia_kernel::{ReleaseReason, cause};
use talia_model::*;
use talia_prims::meter;
use talia_provider::*;

use crate::manager::{Inner, Live, Release, TurnKey};

/// Longer than the adapters' own 10 s, so theirs ends first when the agent
/// answers at all.
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(15);

/// `providerThreadLoadKey`: what a native thread was loaded with.
#[derive(Clone, PartialEq)]
pub(crate) struct LoadKey {
    thread: String,
    selection: Option<ModelSelection>,
    policy: Option<RuntimePolicy>,
}

impl LoadKey {
    fn new(
        thread: &ProviderThread,
        selection: Option<&ModelSelection>,
        policy: Option<&RuntimePolicy>,
    ) -> Self {
        let mut selection = selection.cloned();
        // `normalizeCodexThreadLoadModelSelection`: Codex takes the effort with
        // each turn, so another one does not load the thread again.
        if thread.driver.as_str() == "codex"
            && let Some(selection) = &mut selection
            && let Some(options) = &mut selection.options
        {
            options.retain(|option| option.id.as_str() != "reasoningEffort");
            if options.is_empty() {
                selection.options = None;
            }
        }
        Self {
            thread: Self::native(thread),
            selection,
            policy: policy.cloned(),
        }
    }

    fn native(thread: &ProviderThread) -> String {
        thread.native_thread_ref.as_ref().map_or_else(
            || thread.id.to_string(),
            |native| {
                let id = native.native_id.as_ref().map_or("null", |id| id.as_str());
                format!("{}:{id}", native.driver)
            },
        )
    }

    pub fn is_of(&self, thread: &ProviderThread) -> bool {
        self.thread == Self::native(thread)
    }
}

pub(crate) struct Exposed {
    inner: Arc<Inner>,
    live: Arc<Live>,
}

/// A turn that was announced to the manager. Taken back unless the agent
/// accepted it: a start that failed may never report an end.
struct Starting<'a> {
    exposed: &'a Exposed,
    thread_id: ThreadId,
    turn: TurnKey,
    accepted: bool,
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        if !self.accepted {
            let (inner, live) = (&self.exposed.inner, &self.exposed.live);
            inner.mark_idle(live, &self.turn);
            // The failed start may have lost the native thread, so the next one
            // has to load it again.
            inner.forget_loaded(live, &self.thread_id);
        }
    }
}

/// Counts as a preparation until dropped, also when its caller gives up.
struct Preparing<'a>(&'a Exposed);

impl<'a> Preparing<'a> {
    fn new(exposed: &'a Exposed) -> Self {
        let (inner, live) = (&exposed.inner, &exposed.live);
        inner.entry(live, |entry| entry.preparing_compactions += 1);
        Self(exposed)
    }
}

impl Drop for Preparing<'_> {
    fn drop(&mut self) {
        let (inner, live) = (&self.0.inner, &self.0.live);
        inner.entry(live, |entry| entry.preparing_compactions -= 1);
    }
}

/// A copy that is applied or discarded no longer holds its session, however the
/// call ends.
struct Used<'a>(&'a Exposed, &'a PreparedCompaction);

impl Drop for Used<'_> {
    fn drop(&mut self) {
        let (inner, live) = (&self.0.inner, &self.0.live);
        inner.entry(live, |entry| {
            entry.ready_compactions.remove(&self.1.native_thread_id)
        });
    }
}

impl Exposed {
    pub fn new(inner: Arc<Inner>, live: Arc<Live>) -> Self {
        Self { inner, live }
    }

    fn runtime(&self) -> &dyn SessionRuntime {
        &*self.live.runtime
    }

    /// `turnMetrics`: what the agent is asked about a turn, counted by how it
    /// ends; only a sent turn is timed.
    async fn measured(
        &self,
        operation: &str,
        model: Option<&str>,
        work: impl Future<Output = Result<(), AdapterError>>,
    ) -> Result<(), AdapterError> {
        let mut labels = vec![
            ("provider", self.driver().as_str().to_owned()),
            ("operation", operation.to_owned()),
        ];
        if let Some(family) = model.and_then(meter::model_family) {
            labels.push(("modelFamily", family.to_owned()));
        }
        let timer = (operation == "send").then_some(&meter::PROVIDER_TURN_DURATION);
        meter::measured(&meter::PROVIDER_TURNS, timer, labels, work).await
    }

    async fn attach(&self, thread_id: &ThreadId) {
        if let Err(error) = self.inner.attach(&self.live, thread_id).await {
            tracing::warn!(session = %self.live.id, thread = %thread_id, %error, "could not attach a thread to its session");
        }
    }

    async fn starting(&self, input: &StartTurn) -> Result<Starting<'_>, AdapterError> {
        self.attach(&input.thread_id).await;
        let (inner, live) = (&self.inner, &self.live);
        inner.hold_loaded(live, &input.thread_id, &input.provider_thread);
        let turn = (input.provider_thread.id.clone(), input.run_ordinal);
        if self.inner.mark_busy(&self.live, turn.clone()) {
            return Ok(Starting {
                exposed: self,
                thread_id: input.thread_id.clone(),
                turn,
                accepted: false,
            });
        }
        Err(AdapterError::TurnStart {
            driver: self.driver().clone(),
            thread: input.thread_id.clone(),
            provider_thread: input.provider_thread.id.clone(),
            run: input.run_id.clone(),
            refused_before_prompt: false,
            cause: Some(cause(
                "The provider session was released while the turn started.",
            )),
        })
    }

    /// A document attached before its text could be made gets it now.
    async fn prepare(&self, attachments: &[ChatAttachment]) {
        if let Some(texts) = self.inner.deps.attachment_texts.get() {
            texts.prepare(attachments).await;
        }
    }

    fn agent_feedback(&self) -> String {
        // An agent that is offered no tool is told of none.
        if !talia_kernel::AGENT_FEEDBACK_OFFERED {
            return "off".to_owned();
        }
        let settings = self.inner.deps.settings.get();
        let mode = settings.map(|settings| settings.current().agent_feedback.mode);
        mode.map_or("off", |mode| mode.as_str()).to_owned()
    }
}

#[async_trait]
impl SessionRuntime for Exposed {
    fn instance_id(&self) -> &ProviderInstanceId {
        self.runtime().instance_id()
    }
    fn driver(&self) -> &ProviderDriverKind {
        self.runtime().driver()
    }
    fn provider_session(&self) -> &ProviderSession {
        self.runtime().provider_session()
    }
    fn shown_session(&self) -> ProviderSession {
        self.runtime().shown_session()
    }
    fn features(&self) -> SessionFeatures {
        self.runtime().features()
    }
    fn idle_timeout_ms(&self) -> Option<u64> {
        self.runtime().idle_timeout_ms()
    }
    fn viewed_idle_timeout_ms(&self) -> Option<u64> {
        self.runtime().viewed_idle_timeout_ms()
    }
    async fn viewed_idle_invalidated(&self) {
        self.runtime().viewed_idle_invalidated().await;
    }
    fn is_usage_login_current(&self, retry: Option<(&str, &str)>) -> Option<bool> {
        self.runtime().is_usage_login_current(retry)
    }
    fn model_context_window(&self, selection: &ModelSelection) -> Option<u64> {
        self.runtime().model_context_window(selection)
    }
    fn can_reuse_context_usage(&self, previous: &ModelSelection, next: &ModelSelection) -> bool {
        self.runtime().can_reuse_context_usage(previous, next)
    }
    fn mcp_apps(&self) -> Option<&dyn McpApps> {
        self.runtime().mcp_apps()
    }
    fn mcp_sign_in(&self) -> Option<&dyn McpSignIn> {
        self.runtime().mcp_sign_in()
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        self.attach(&input.thread_id).await;
        let (thread_id, selection) = (input.thread_id.clone(), input.model_selection.clone());
        let policy = input.runtime_policy.clone();
        let thread = self.runtime().ensure_thread(input).await?;
        self.live.caught_up().await;
        let key = LoadKey::new(&thread, Some(&selection), Some(&policy));
        self.inner.mark_loaded(&self.live, &thread_id, key);
        Ok(thread)
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let thread_id = input.thread_id.as_ref();
        let thread_id = thread_id.or(input.provider_thread.app_thread_id.as_ref());
        let Some(thread_id) = thread_id.cloned() else {
            return self.runtime().resume_thread(input).await;
        };
        self.attach(&thread_id).await;
        let selection = input.model_selection.clone();
        let policy = input.runtime_policy.clone();
        let key =
            |thread: &ProviderThread| LoadKey::new(thread, selection.as_ref(), policy.as_ref());
        let wanted = key(&input.provider_thread);
        // Before the look, so that it is not unloaded between it and the turn.
        let (inner, live) = (&self.inner, &self.live);
        inner.hold_loaded(live, &thread_id, &input.provider_thread);
        if self.inner.is_loaded(&self.live, &thread_id, &wanted) {
            return Ok(input.provider_thread);
        }
        let thread = self.runtime().resume_thread(input).await?;
        // What the agent found running in the thread is stored by the session,
        // and the start of the run by its caller: stored after the start, it
        // would show an idle thread while the run goes on.
        self.live.caught_up().await;
        self.inner.mark_loaded(&self.live, &thread_id, key(&thread));
        Ok(thread)
    }

    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        self.attach(&input.target_thread).await;
        let target = input.target_thread.clone();
        let (selection, policy) = (input.model_selection.clone(), input.runtime_policy.clone());
        let thread = self.runtime().fork_thread(input).await?;
        // A run starts next here too.
        self.live.caught_up().await;
        let key = LoadKey::new(&thread, selection.as_ref(), policy.as_ref());
        self.inner.mark_loaded(&self.live, &target, key);
        Ok(thread)
    }

    async fn start_turn(&self, mut input: StartTurn) -> Result<(), AdapterError> {
        let mut starting = self.starting(&input).await?;
        self.inner
            .keep_mcp_alive(&self.live, &input.thread_id, &starting.turn);
        self.prepare(&input.message.attachments).await;
        input.agent_feedback = Some(self.agent_feedback());
        let model = input.model_selection.model.clone();
        let sent = self.runtime().start_turn(input);
        self.measured("send", Some(model.as_str()), sent).await?;
        starting.accepted = true;
        Ok(())
    }

    async fn compact_thread(&self, input: StartTurn) -> Result<(), AdapterError> {
        let mut starting = self.starting(&input).await?;
        let model = input.model_selection.model.clone();
        let compacted = self.runtime().compact_thread(input);
        self.measured("compact", Some(model.as_str()), compacted)
            .await?;
        starting.accepted = true;
        Ok(())
    }

    fn prepares_compaction(&self) -> bool {
        self.runtime().prepares_compaction()
    }
    fn compaction_requires_unpinned_head(&self) -> bool {
        self.runtime().compaction_requires_unpinned_head()
    }
    async fn compaction_threshold(&self, native_thread_id: &str) -> Option<u64> {
        self.runtime().compaction_threshold(native_thread_id).await
    }
    async fn prepare_compaction(
        &self,
        thread: &ProviderThread,
        selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        let _preparing = Preparing::new(self);
        let prepared = self.runtime().prepare_compaction(thread, selection);
        let prepared = prepared.await?;
        if let Some(copy) = &prepared {
            self.inner.entry(&self.live, |entry| {
                entry
                    .ready_compactions
                    .insert(copy.native_thread_id.clone())
            });
        }
        Ok(prepared)
    }
    async fn apply_prepared_compaction(
        &self,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
        selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        let _used = Used(self, prepared);
        let runtime = self.runtime();
        runtime
            .apply_prepared_compaction(thread, prepared, selection)
            .await
    }
    async fn discard_prepared_compaction(&self, prepared: &PreparedCompaction) {
        let _used = Used(self, prepared);
        self.runtime().discard_prepared_compaction(prepared).await;
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        self.inner.touch(&self.live);
        self.prepare(&input.message.attachments).await;
        let steered = self.runtime().steer_turn(input);
        self.measured("steer", None, steered).await
    }

    /// An agent that is out of memory may never answer, and nobody may wait for
    /// it without a limit.
    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        let timed_out = AdapterError::InterruptTimeout {
            driver: self.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            timeout_ms: 15_000,
        };
        // As upstream's adapter, whose scope is closing then: the turn of the
        // run that failed stays running until the next one stops it.
        if self.live.launch.retired() {
            return Err(AdapterError::Interrupt {
                driver: self.driver().clone(),
                thread: input.provider_thread.id.clone(),
                turn: input.provider_turn_id.clone(),
                cause: Some(cause("The provider instance was reconfigured.")),
            });
        }
        self.inner.touch(&self.live);
        let clock = &*self.inner.env().clock;
        let interrupt = self.runtime().interrupt_turn(input);
        // The time limit is inside what is counted, as upstream's: an agent
        // that does not answer is a failure, not an interrupted caller.
        let interrupted = async {
            let done = talia_prims::timeout(clock, INTERRUPT_TIMEOUT, interrupt).await;
            done.unwrap_or(Err(timed_out))
        };
        self.measured("interrupt", None, interrupted).await
    }

    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.inner.touch(&self.live);
        let answered = self.runtime().respond_to_request(input);
        self.measured("runtime-request-response", None, answered)
            .await
    }
    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        self.runtime().read_thread_snapshot(thread).await
    }
    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        self.runtime().rollback_thread(input).await
    }
    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        self.runtime().has_background_work(thread).await
    }
    async fn await_background_tasks(
        &self,
        input: AwaitTasks,
    ) -> Result<Result<Vec<String>, UnmatchedTasks>, AdapterError> {
        self.runtime().await_background_tasks(input).await
    }
    async fn end_restart_load(&self, thread: &ProviderThread, run: &RunId) {
        self.runtime().end_restart_load(thread, run).await;
    }
    fn retry_restart_load(&self, thread: &ProviderThread, run: &RunId, retry: &RunId) {
        self.runtime().retry_restart_load(thread, run, retry);
    }
    async fn upload_feedback(
        &self,
        thread: &ProviderThread,
        reason: Option<String>,
    ) -> Option<Result<String, AdapterError>> {
        self.runtime().upload_feedback(thread, reason).await
    }
    async fn native_turn_kept(
        &self,
        thread: &ProviderThread,
        native_turn_id: &str,
    ) -> Result<bool, AdapterError> {
        self.runtime()
            .native_turn_kept(thread, native_turn_id)
            .await
    }
    async fn inject_history(
        &self,
        thread: &ProviderThread,
        messages: Vec<HistoricalMessage>,
        context: String,
    ) -> Result<bool, AdapterError> {
        self.runtime()
            .inject_history(thread, messages, context)
            .await
    }
    async fn apply_model_selection(
        &self,
        thread: &ProviderThread,
        selection: ModelSelection,
    ) -> Result<(), AdapterError> {
        self.runtime()
            .apply_model_selection(thread, selection)
            .await
    }
    async fn apply_thread_title(
        &self,
        thread: &ProviderThread,
        title: String,
    ) -> Result<(), AdapterError> {
        self.runtime().apply_thread_title(thread, title).await
    }
    async fn stop_task(&self, thread: &ProviderThread, task: String) -> Result<(), AdapterError> {
        self.runtime().stop_task(thread, task).await
    }
    async fn stop_subagent(
        &self,
        input: StopSubagent,
    ) -> Result<Option<SubagentOutcome>, AdapterError> {
        self.runtime().stop_subagent(input).await
    }
    async fn unload_thread(
        &self,
        thread: &ProviderThread,
        await_closed: bool,
    ) -> Result<(), AdapterError> {
        self.runtime().unload_thread(thread, await_closed).await
    }
    async fn archive_thread(&self, thread: &ProviderThread) -> Result<(), AdapterError> {
        self.runtime().archive_thread(thread).await
    }
    fn is_thread_archived(&self, thread: &ProviderThread) -> bool {
        self.runtime().is_thread_archived(thread)
    }

    /// Releases the session. Closing the process alone would look like its
    /// death to everybody else.
    async fn close(&self) {
        let release = Release::new(ReleaseReason::ManualShutdown, None).only(&self.live);
        if let Err(error) = self.inner.release(&self.live.id, release).await {
            tracing::warn!(session = %self.live.id, %error, "could not record the end of a session");
        }
    }
}
