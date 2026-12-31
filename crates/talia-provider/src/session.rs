use std::sync::Arc;

use async_trait::async_trait;
use talia_model::*;
use tokio::sync::mpsc;

use crate::apps::McpApps;
use crate::compaction::PreparedCompaction;
use crate::error::AdapterError;
use crate::event::AdapterEvent;
use crate::input::*;
use crate::sign_in::McpSignIn;

/// What a session can do beyond the required calls. Upstream asks whether the
/// optional method exists; here the session says so and the default body of the
/// method is never reached for a feature it did not claim.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionFeatures {
    pub resume_turn: bool,
    pub compact: bool,
    pub inject_history: bool,
    pub apply_model_selection: bool,
    pub apply_thread_title: bool,
    pub stop_task: bool,
    pub stop_subagent: bool,
    pub unload_thread: bool,
    pub await_background_tasks: bool,
    /// The thread stays at work while such a task is waited for, so it cannot
    /// show that the wait needs the user (`holdsTurnForBackgroundWait`).
    pub holds_turn_for_background_wait: bool,
    /// Upstream's `backgroundTasksEndWithProcess`.
    pub background_tasks_end_with_process: bool,
    pub reports_steer_acceptance: bool,
    /// Results of delegated tasks and messages of other threads arrive as
    /// references that the agent reads with a tool.
    pub prefers_message_references: bool,
    /// Says which steers a prompt brought along that the turn before it did not
    /// read (`supportsRestartSteerReceipts`).
    pub restart_steer_receipts: bool,
    /// Whether a new process can go on with a thread of this one. `None` when
    /// the capabilities say it (`supportsNativeResume`).
    pub can_resume_after_restart: Option<bool>,
    /// May drop the request of a turn that was cancelled, and can say whether it
    /// did ([`SessionRuntime::native_turn_kept`]).
    pub native_turn_kept: bool,
}

/// Marks background tasks the agent will go on from, by the ids it saw
/// (`awaitBackgroundTasks`). Each mark replaces the last.
#[derive(Clone, Debug, PartialEq)]
pub struct AwaitTasks {
    pub provider_thread: ProviderThread,
    pub task_ids: Vec<String>,
    /// `false` takes the mark back.
    pub awaited: bool,
    /// Only a person can end this work, so the thread asks for input instead of
    /// showing that it works.
    pub needs_user_action: bool,
    /// What the person has to do (`userAction`, talia's own addition to a
    /// background task). Only with `needs_user_action`.
    pub user_action: Option<serde_json::Value>,
}

/// Why none of the tasks matched: whether the session ever listed one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnmatchedTasks {
    Finished,
    NeverListed,
    Unknown,
}

/// The one stream of a session, in the order things happened. It ends with an
/// error when the agent process dies, and without one after `close`.
pub type AdapterEvents = mpsc::Receiver<Result<AdapterEvent, AdapterError>>;

/// The same as an adapter gives it, with no limit, as upstream's queue has none.
///
/// It is the very queue that the adapter reports into, with nothing in between that carries the
/// events on: the session counts what waits here to know when all that the adapter has reported is
/// stored (`caught_up` in `talia-sessions`), and what is still on its way would be missed. What the
/// agent has written and the adapter has not reported yet is not counted.
pub type ReportedEvents = mpsc::UnboundedReceiver<Result<AdapterEvent, AdapterError>>;

/// A live agent process (`ProviderAdapterSessionRuntime`).
///
/// Calls return once the agent accepted them. What follows arrives as events.
#[async_trait]
pub trait SessionRuntime: Send + Sync {
    fn instance_id(&self) -> &ProviderInstanceId;
    fn driver(&self) -> &ProviderDriverKind;
    fn provider_session(&self) -> &ProviderSession;
    /// The session as clients should see it now, with what its start is doing
    /// (`startupPhase`).
    fn shown_session(&self) -> ProviderSession {
        self.provider_session().clone()
    }
    fn features(&self) -> SessionFeatures {
        SessionFeatures::default()
    }
    fn idle_timeout_ms(&self) -> Option<u64> {
        None
    }
    /// How long a thread that somebody looks at stays loaded in a process that
    /// several threads share (`viewedIdlePolicy`); `None` when a viewer changes
    /// nothing.
    fn viewed_idle_timeout_ms(&self) -> Option<u64> {
        None
    }
    /// Ends when that hold no longer counts, because what the process was
    /// started with has changed (`ViewedIdlePolicy.invalidated`).
    async fn viewed_idle_invalidated(&self) {
        std::future::pending().await
    }
    /// Whether the account's login is still the one the session was opened
    /// with (`isUsageLoginCurrent`); `None` when the session cannot tell.
    /// `retry` is the login the account is known to have now, by email and
    /// workspace, for a retry that is still running.
    fn is_usage_login_current(&self, _retry: Option<(&str, &str)>) -> Option<bool> {
        None
    }
    /// The context window of a selection, when the adapter knows it before the
    /// agent has answered with it (`getModelContextWindow`).
    fn model_context_window(&self, _selection: &ModelSelection) -> Option<u64> {
        None
    }
    /// Whether the window reported under `previous` holds under `next`
    /// (`canReuseContextUsage`).
    fn can_reuse_context_usage(&self, _previous: &ModelSelection, _next: &ModelSelection) -> bool {
        false
    }
    /// None when the agent cannot serve MCP apps.
    fn mcp_apps(&self) -> Option<&dyn McpApps> {
        None
    }
    /// None when the agent has no sign-in of its own for MCP servers.
    fn mcp_sign_in(&self) -> Option<&dyn McpSignIn> {
        None
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError>;
    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError>;
    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError>;
    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError>;
    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError>;
    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError>;
    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError>;
    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError>;
    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError>;

    /// A session that cannot tell is treated as busy by its callers.
    async fn has_background_work(&self, _thread: Option<&ProviderThread>) -> bool {
        false
    }

    /// The tasks that matched. The others are not running on this thread, and
    /// nothing changes for them. Only with
    /// [`SessionFeatures::await_background_tasks`].
    async fn await_background_tasks(
        &self,
        _input: AwaitTasks,
    ) -> Result<Result<Vec<String>, UnmatchedTasks>, AdapterError> {
        Ok(Err(UnmatchedTasks::Unknown))
    }

    /// False when the native session no longer holds the request of a
    /// cancelled turn.
    async fn native_turn_kept(
        &self,
        _thread: &ProviderThread,
        _native_turn_id: &str,
    ) -> Result<bool, AdapterError> {
        Err(self.unsupported("native turn kept"))
    }
    async fn compact_thread(&self, _input: StartTurn) -> Result<(), AdapterError> {
        Err(self.unsupported("compact"))
    }
    /// Whether the session can compact a copy of a thread while the thread
    /// goes on (upstream: `prepareCompaction` is there). The four calls below
    /// only mean something then.
    fn prepares_compaction(&self) -> bool {
        false
    }
    /// A pinned head of a provider thread means a rewind for this agent; for
    /// others the head advances after every turn.
    fn compaction_requires_unpinned_head(&self) -> bool {
        false
    }
    /// Where the agent compacts this native thread by itself, when it knows
    /// and the token usage does not say.
    async fn compaction_threshold(&self, _native_thread_id: &str) -> Option<u64> {
        None
    }
    /// Copies the native thread at its latest completed point and compacts the
    /// copy, without touching the live thread or its turn. `Ok(None)`: there
    /// is no usable cut yet. A call whose future is dropped, or which fails,
    /// removes what it made.
    async fn prepare_compaction(
        &self,
        _thread: &ProviderThread,
        _selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        Err(self.unsupported("prepare compaction"))
    }
    /// Called only while no turn runs on the thread. Adds what the thread got
    /// after the cut to the copy and returns the same provider thread on the
    /// copy. `Ok(None)`: the thread moved on, and the caller goes on as if
    /// there were no copy. `selection` is the one the copy was made with.
    async fn apply_prepared_compaction(
        &self,
        _thread: &ProviderThread,
        _prepared: &PreparedCompaction,
        _selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        Ok(None)
    }
    /// Removes a copy that will not be used, as far as it can be.
    async fn discard_prepared_compaction(&self, _prepared: &PreparedCompaction) {}
    /// False when the agent refused the history and the caller sends it as text.
    async fn inject_history(
        &self,
        _thread: &ProviderThread,
        _messages: Vec<HistoricalMessage>,
        _context: String,
    ) -> Result<bool, AdapterError> {
        Ok(false)
    }
    async fn apply_model_selection(
        &self,
        _thread: &ProviderThread,
        _selection: ModelSelection,
    ) -> Result<(), AdapterError> {
        Err(self.unsupported("model selection"))
    }
    async fn apply_thread_title(
        &self,
        _thread: &ProviderThread,
        _title: String,
    ) -> Result<(), AdapterError> {
        Err(self.unsupported("thread title"))
    }
    async fn stop_task(
        &self,
        _thread: &ProviderThread,
        _task_id: String,
    ) -> Result<(), AdapterError> {
        Err(self.unsupported("stop task"))
    }
    async fn stop_subagent(
        &self,
        _input: StopSubagent,
    ) -> Result<Option<SubagentOutcome>, AdapterError> {
        Err(self.unsupported("stop subagent"))
    }
    async fn unload_thread(
        &self,
        _thread: &ProviderThread,
        _await_closed: bool,
    ) -> Result<(), AdapterError> {
        Err(self.unsupported("unload thread"))
    }
    /// [`Self::unload_thread`] that also hides the thread in the agent's own
    /// clients until it is resumed (`archive`). An agent that cannot do that
    /// only unloads it.
    async fn archive_thread(&self, thread: &ProviderThread) -> Result<(), AdapterError> {
        self.unload_thread(thread, false).await
    }
    /// True while an archive holds: the thread is unloaded and need not be
    /// archived again.
    fn is_thread_archived(&self, _thread: &ProviderThread) -> bool {
        false
    }

    /// Stops what a load for a restart keeps at work for `run`, once that run
    /// ended for good before its turn began. A load for another run stays.
    async fn end_restart_load(&self, _thread: &ProviderThread, _run: &RunId) {}

    /// Hands the load of `run` to `retry`, the run that tries it again.
    fn retry_restart_load(&self, _thread: &ProviderThread, _run: &RunId, _retry: &RunId) {}

    /// Sends the logs of a thread to those who make the agent, and answers with
    /// what they call it. `None`: this agent has no such thing.
    async fn upload_feedback(
        &self,
        _thread: &ProviderThread,
        _reason: Option<String>,
    ) -> Option<Result<String, AdapterError>> {
        None
    }

    /// Ends the process and waits for it. Upstream does this by closing the
    /// session's scope.
    async fn close(&self);
    /// [`Self::close`] for an agent that no longer answers: its processes are
    /// killed at once.
    async fn force_close(&self) {
        self.close().await;
    }

    /// The error of a default body: a caller ignored [`SessionFeatures`].
    fn unsupported(&self, what: &str) -> AdapterError {
        AdapterError::Protocol {
            driver: self.driver().clone(),
            detail: format!("{what} is not supported by this session"),
            reason: None,
            payload: None,
            cause: None,
        }
    }
}

pub struct OpenAdapterSession {
    pub runtime: Arc<dyn SessionRuntime>,
    pub events: ReportedEvents,
}

/// One configured provider instance (`ProviderAdapter`).
#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    fn instance_id(&self) -> &ProviderInstanceId;
    fn driver(&self) -> &ProviderDriverKind;
    /// Instances with the same key can continue each other's native threads
    /// (`continuationIdentity`).
    fn continuation_key(&self) -> String {
        format!("{}:instance:{}", self.driver(), self.instance_id())
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError>;
    async fn plan_selection_transition(
        &self,
        current: &ModelSelection,
        target: &ModelSelection,
        session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError>;
    /// Text that cannot steer a running turn, such as a native slash command.
    async fn needs_own_turn(&self, _text: &str, _thread: &ProviderThreadId) -> bool {
        false
    }
    async fn open_session(&self, input: OpenSession) -> Result<OpenAdapterSession, AdapterError>;
}

/// The configured instances (`ProviderAdapterRegistry.ts:47-62`). Provided by
/// `talia-providers`; an adapter crate only provides its factory.
#[async_trait]
pub trait AdapterCatalog: Send + Sync {
    /// `None` when no such instance is configured.
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>>;
    async fn list(&self) -> Vec<ProviderInstanceId>;
    /// Why [`Self::get`] has nothing for this instance.
    fn missing(&self, instance: &ProviderInstanceId) -> String {
        adapter_missing(instance, instance.as_str())
    }
    /// The instance's settings entry, secrets filled in, for telling later
    /// whether a process was started with others. `None` when no such
    /// instance is configured, or the registry has no settings.
    async fn instance_settings(&self, _instance: &ProviderInstanceId) -> Option<serde_json::Value> {
        None
    }
    /// What a provider switch asks about an instance (`getMetadata`). `None`
    /// when no such instance is configured. The default is upstream's for a
    /// registry without instance settings.
    async fn metadata(&self, instance: &ProviderInstanceId) -> Option<InstanceMetadata> {
        let adapter = self.get(instance).await?;
        Some(InstanceMetadata {
            driver: adapter.driver().clone(),
            continuation_key: adapter.continuation_key(),
            enabled: true,
        })
    }
}

/// `ProviderAdapterRegistryLookupError`, for an instance of `driver`. An import
/// brings threads of agents that only a T3 Code runs, and their accounts.
#[must_use]
pub fn adapter_missing(instance: &ProviderInstanceId, driver: &str) -> String {
    if instance.as_str() == "grok" {
        "The legacy Grok Build ACP integration was retired. Choose another provider to continue."
            .to_owned()
    } else if driver == "githubCopilot" {
        "talia cannot use this GitHub Copilot account. Pick another agent to go on in this thread. \
         GitHub Copilot can be added from the ACP Registry, in Settings > Providers."
            .to_owned()
    } else if driver == "cursor" {
        "talia cannot run Grok Build yet. Pick another agent to go on in this thread.".to_owned()
    } else {
        format!("No orchestration provider adapter is registered for {instance}.")
    }
}

/// How one configured instance relates to the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceMetadata {
    pub driver: ProviderDriverKind,
    /// Instances with the same key can continue each other's native threads.
    pub continuation_key: String,
    pub enabled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_that_only_another_app_runs_is_named_plainly() {
        let told = |id: &str, driver: &str| {
            adapter_missing(&ProviderInstanceId::new(id.to_owned()).unwrap(), driver)
        };
        for id in ["githubCopilot", "work"] {
            let told = told(id, "githubCopilot");
            assert!(told.starts_with("talia cannot use this GitHub Copilot account."));
        }
        for id in ["cursor", "work"] {
            assert!(told(id, "cursor").starts_with("talia cannot run Grok Build yet."));
        }
        // As upstream says it.
        assert_eq!(
            told("claudeAgent", "claudeAgent"),
            "No orchestration provider adapter is registered for claudeAgent."
        );
        assert!(told("grok", "grok").starts_with("The legacy Grok Build ACP integration"));
    }
}
