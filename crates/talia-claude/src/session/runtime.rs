//! The session as its callers see it (`ProviderAdapterV2SessionRuntime`).

use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::Query;
use talia_claude_cli::transcripts::TranscriptState;
use talia_claude_events::{SubagentEnd, TurnError, Unmatched};
use talia_kernel::cause;
use talia_model::*;
use talia_prims::js;
use talia_provider::*;
use tokio_util::sync::CancellationToken;

use super::open::turn_error;
use super::{Shared, native_id, record};
use crate::adapter::{DRIVER, driver, protocol};

/// How long the CLI has to say how a subagent it was told to stop ended.
const STOP_CONFIRMED: Duration = Duration::from_secs(2);

pub(super) struct ClaudeSession(Arc<Shared>);

impl ClaudeSession {
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self(shared)
    }

    pub(super) fn shared(&self) -> &Shared {
        &self.0
    }
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// `normalizeClaudeSessionTitle`: the contract has no blank titles.
fn stored_title(title: &str) -> Option<&str> {
    Some(js::trim(title)).filter(|title| !title.is_empty())
}

impl Shared {
    /// Ends the stream of events and closes the CLI.
    /// Returns the CLI that is told to close here.
    fn end(&self) -> Option<(Query, CancellationToken)> {
        self.ended.cancel();
        let live = {
            let mut state = self.lock();
            // Upstream stops reading the CLI first, so the end of it is no news:
            // a turn that runs is left as it is.
            // Questions are closed, because nothing would read an answer.
            state.cancel_requests(self.adapter.host.env.now());
            state.out = None;
            state.mark_stopping()
        };
        let (_, query, closed) = live?;
        query.close();
        Some((query, closed))
    }

    async fn resume(&self, input: &ResumeThread) -> Result<ProviderThread, AdapterError> {
        let mut thread = input.provider_thread.clone();
        if let Some(native) = native_id(&input.provider_thread) {
            let live = self
                .lock()
                .live
                .as_ref()
                .is_some_and(|it| it.native == native);
            self.lock().events.renew_marks(native, &mut thread);
            // A live CLI has the conversation even before it is written down.
            if !live {
                let lost = &self.adapter.missing;
                if lost
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains(native)
                {
                    return Err(protocol(format!(
                        "Claude Code has no conversation {native} to resume."
                    )));
                }
                let cwd = input.runtime_policy.as_ref().and_then(|it| it.cwd.clone());
                let cwd = cwd.unwrap_or_else(|| self.session.cwd.as_str().to_owned());
                let found = self.transcripts.state(native, Path::new(&cwd)).await;
                // One that cannot be read is left for the CLI to judge.
                let found = found.unwrap_or(TranscriptState::Unreadable);
                let gone = match found {
                    TranscriptState::Empty | TranscriptState::Missing => true,
                    TranscriptState::Unreadable => input.imported_native_session,
                    TranscriptState::Conversation => false,
                };
                if gone {
                    return Err(protocol(format!(
                        "Claude session {native} has no conversation to resume."
                    )));
                }
                if found == TranscriptState::Conversation {
                    self.lock().opened.insert(native.to_owned());
                }
            }
        }
        thread.provider_session_id = Some(self.session_id.clone());
        thread.status = record(json!("idle"))?;
        thread.updated_at = self.adapter.host.env.now();
        Ok(thread)
    }

    /// `interruptTurn`.
    async fn interrupt(self: &Arc<Self>, input: &InterruptTurn) -> Result<bool, AdapterError> {
        let native = native_id(&input.provider_thread);
        // The CLI that a Stop between turns closes.
        let mut idle_process = None;
        let (process, native) = {
            let mut state = self.lock();
            let native = native.map(|native| state.events.native_thread_id(native).to_owned());
            let idle = state.events.active_turn().is_none();
            if idle && input.request_runtime_restart {
                let Some(native) = native else {
                    return Ok(true);
                };
                let live = state.live.as_ref();
                if live.is_none_or(|live| live.native != native) {
                    drop(state);
                    self.update(|state, now| state.events.abandon_background(&native, now));
                    return Ok(true);
                }
                idle_process = live.map(|live| live.process);
                (None, Some(native))
            } else if let Some(live) = &state.live {
                let process = live.process;
                state
                    .events
                    .interrupt(&input.provider_turn_id)
                    .map_err(|error: TurnError| turn_error(error))?;
                (Some(process), native)
            } else {
                return Err(protocol(format!(
                    "Claude provider thread {} has no live query.",
                    input.provider_thread.id
                )));
            }
        };
        match process {
            Some(process) => self
                .stop(process)
                .await
                .map_err(|error| AdapterError::Protocol {
                    driver: driver(),
                    detail: error.to_string(),
                    reason: None,
                    payload: None,
                    cause: Some(Arc::new(error)),
                }),
            // Nothing runs; the next turn gets a new CLI.
            None => {
                self.close_live().await;
                // A turn that started meanwhile runs on another CLI, whose
                // background work goes on.
                if let Some(native) = native {
                    self.update(|state, now| {
                        let live = state.live.as_ref();
                        match live.is_none_or(|live| Some(live.process) == idle_process) {
                            true => state.events.abandon_background(&native, now),
                            false => Default::default(),
                        }
                    });
                }
                Ok(true)
            }
        }
    }

    /// A thread with a session id nobody used.
    pub(super) fn new_thread(&self, app_thread: Value) -> Value {
        self.thread_of(app_thread, &self.adapter.host.env.uuids.v4())
    }

    /// `makeProviderThread`.
    pub(super) fn thread_of(&self, app_thread: Value, native: &str) -> Value {
        let now = self.adapter.host.env.now();
        json!({
            "id": derive::provider_thread(&driver(), None, native),
            "driver": DRIVER,
            "providerInstanceId": self.adapter.id,
            "providerSessionId": self.session_id,
            "appThreadId": app_thread,
            "ownerNodeId": null,
            "nativeThreadRef": { "driver": DRIVER, "nativeId": native, "strength": "strong" },
            "nativeConversationHeadRef": null,
            "status": "idle",
            "firstRunOrdinal": null,
            "lastRunOrdinal": null,
            "handoffIds": [],
            "forkedFrom": null,
            "createdAt": now,
            "updatedAt": now,
        })
    }

    /// `closeLiveQueryForNativeThread`.
    pub(super) async fn close_live_of(&self, native: &str) {
        let is_live = {
            let state = self.lock();
            let known = state.events.native_thread_id(native);
            { state.live.as_ref() }.is_some_and(|live| live.native == known)
        };
        if is_live {
            self.close_live().await;
        }
    }

    pub(super) async fn close_live(&self) {
        let live = self.lock().mark_stopping();
        if let Some((_, query, closed)) = live {
            query.close();
            self.gone(&query, &closed).await;
        }
    }
}

#[async_trait]
impl SessionRuntime for ClaudeSession {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.0.adapter.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.0.adapter.driver
    }

    fn provider_session(&self) -> &ProviderSession {
        &self.0.session
    }

    fn shown_session(&self) -> ProviderSession {
        let mut session = self.0.session.clone();
        session.startup_phase = self.0.lock().events.shown_startup_phase();
        session
    }

    fn model_context_window(&self, selection: &ModelSelection) -> Option<u64> {
        self.0.lock().events.context_window(selection)
    }

    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            resume_turn: true,
            compact: true,
            apply_model_selection: true,
            apply_thread_title: true,
            reports_steer_acceptance: true,
            await_background_tasks: true,
            background_tasks_end_with_process: true,
            stop_task: true,
            stop_subagent: true,
            ..SessionFeatures::default()
        }
    }

    fn mcp_apps(&self) -> Option<&dyn McpApps> {
        Some(self)
    }
    fn mcp_sign_in(&self) -> Option<&dyn McpSignIn> {
        Some(self)
    }

    /// Stops a workflow; other background work is stopped another way.
    async fn stop_task(&self, thread: &ProviderThread, task: String) -> Result<(), AdapterError> {
        let unknown = || protocol("No running workflow task belongs to this provider thread");
        let app_thread = thread.app_thread_id.as_ref().ok_or_else(unknown)?;
        let query = {
            let mut state = self.0.lock();
            let now = self.0.adapter.host.env.now();
            let process = state.events.request_workflow_stop(app_thread, &task, now);
            process.and_then(|process| state.query_of(process))
        };
        let query = query.ok_or_else(unknown)?;
        let stopped = query.stop_task(&task).await;
        self.0
            .lock()
            .events
            .workflow_stop_answered(&task, stopped.is_ok());
        stopped.map_err(|error| protocol(error.to_string()))
    }

    /// Tells the CLI to stop one subagent and waits for its word on how that
    /// ended (`stopSubagent`). `None` when it was taken up again meanwhile.
    async fn stop_subagent(
        &self,
        input: StopSubagent,
    ) -> Result<Option<SubagentOutcome>, AdapterError> {
        let task = input.native_task_id;
        let unknown =
            || protocol("Claude subagent has no known owning task to confirm its outcome.");
        let app_thread = input.provider_thread.app_thread_id.ok_or_else(unknown)?;
        let outcome = |end: SubagentEnd| SubagentOutcome {
            status: end.status,
            completed_at: end.completed_at,
            result: end.result,
        };
        let mut moved = self.0.moved.subscribe();
        let (started_at, query) = {
            let state = self.0.lock();
            let found = state.events.subagent_to_stop(&app_thread, &task);
            let found = found.ok_or_else(unknown)?;
            // A Stop that was asked before the subagent was taken up again is
            // not for what it does now.
            if input
                .requested_at
                .is_some_and(|asked| found.started_at > Some(asked))
            {
                return Ok(None);
            }
            if let Some(end) = found.end {
                return Ok(Some(outcome(end)));
            }
            let query = found.process.and_then(|process| state.query_of(process));
            (found.started_at, query)
        };
        let query = query.ok_or_else(|| {
            protocol("Claude subagent has no live owning query with task stopping support.")
        })?;
        let confirmed = async {
            query.stop_task(&task).await.ok()?;
            loop {
                let found = self.0.lock().events.subagent_to_stop(&app_thread, &task)?;
                if let Some(end) = found.end {
                    return Some((found.started_at, end));
                }
                moved.changed().await.ok()?;
            }
        };
        let clock = &self.0.adapter.host.env.clock;
        let confirmed = talia_prims::clock::timeout(&**clock, STOP_CONFIRMED, confirmed).await;
        let Some((started, end)) = confirmed.flatten() else {
            let why = "Claude subagent Stop was not confirmed by a native outcome.";
            return Err(protocol(why));
        };
        Ok((started == started_at).then(|| outcome(end)))
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let mut thread = self.0.new_thread(json!(input.thread_id));
        if let Some(title) = &input.title {
            thread["nativeMetadata"] = json!({ "title": stored_title(title) });
        }
        record(thread).map_err(|error| AdapterError::EnsureThread {
            driver: driver(),
            thread: input.thread_id,
            cause: Some(cause(error)),
        })
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let resumed = self.0.resume(&input).await;
        resumed.map_err(|error| AdapterError::ResumeThread {
            driver: driver(),
            session: self.0.session_id.clone(),
            thread: input.provider_thread.id,
            cause: Some(cause(error)),
        })
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.0.start_turn(input).await
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        let steered = self.0.steer(&input).await;
        let (thread, turn) = (input.provider_thread.id, input.provider_turn_id);
        match steered {
            Ok(true) => Ok(()),
            Ok(false) => Err(AdapterError::SteerDeclined {
                driver: driver(),
                thread,
                turn,
            }),
            Err(error) => Err(AdapterError::Steer {
                driver: driver(),
                thread,
                turn,
                cause: Some(error),
            }),
        }
    }

    async fn apply_model_selection(
        &self,
        thread: &ProviderThread,
        selection: ModelSelection,
    ) -> Result<(), AdapterError> {
        self.0.select(thread, &selection).await;
        Ok(())
    }

    async fn apply_thread_title(
        &self,
        thread: &ProviderThread,
        title: String,
    ) -> Result<(), AdapterError> {
        self.0.retitle(thread, &title).await;
        Ok(())
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        match self.0.interrupt(&input).await {
            Ok(true) => Ok(()),
            // The turn stays open: Claude may still work, and the user decides
            // whether to force it.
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
        Err(AdapterError::ReadThreadSnapshot {
            driver: driver(),
            thread: thread.id.clone(),
            cause: Some(cause("Claude V2 adapter does not implement snapshots.")),
        })
    }

    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        let rolled_back = self.0.roll_back(&input).await;
        rolled_back.map_err(|error| AdapterError::RollbackThread {
            driver: driver(),
            thread: input.provider_thread.id,
            checkpoint: None,
            cause: Some(error),
        })
    }

    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        let forked = self.0.fork(&input).await;
        forked.map_err(|error| AdapterError::ForkThread {
            driver: driver(),
            thread: input.source.id,
            cause: Some(error),
        })
    }

    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        let state = self.0.lock();
        match thread {
            None => state.events.has_background_work(),
            Some(thread) => native_id(thread)
                .is_some_and(|native| state.events.thread_has_background_work(native, false)),
        }
    }

    async fn await_background_tasks(
        &self,
        input: AwaitTasks,
    ) -> Result<Result<Vec<String>, UnmatchedTasks>, AdapterError> {
        let Some(native) = native_id(&input.provider_thread) else {
            return Ok(Err(UnmatchedTasks::Unknown));
        };
        let AwaitTasks {
            task_ids,
            awaited,
            needs_user_action,
            user_action,
            ..
        } = &input;
        let marked = self.0.try_update(|state, now| {
            let events = &mut state.events;
            Ok::<_, Infallible>(events.await_background_tasks(
                native,
                task_ids,
                *awaited,
                needs_user_action.then_some(user_action.as_ref()),
                now,
            ))
        });
        let marked = marked.unwrap_or_else(|never| match never {});
        Ok(marked.map_err(|why| match why {
            Some(Unmatched::Finished) => UnmatchedTasks::Finished,
            Some(Unmatched::NeverListed) => UnmatchedTasks::NeverListed,
            None => UnmatchedTasks::Unknown,
        }))
    }

    fn prepares_compaction(&self) -> bool {
        true
    }

    fn compaction_requires_unpinned_head(&self) -> bool {
        true
    }

    async fn compaction_threshold(&self, native_thread_id: &str) -> Option<u64> {
        self.0.compaction_threshold(native_thread_id)
    }

    async fn prepare_compaction(
        &self,
        thread: &ProviderThread,
        selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        self.0.prepare_compaction(thread, selection).await
    }

    async fn apply_prepared_compaction(
        &self,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
        _selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        self.0.apply_prepared_compaction(thread, prepared).await
    }

    async fn discard_prepared_compaction(&self, prepared: &PreparedCompaction) {
        self.0.discard_prepared_compaction(prepared).await;
    }

    async fn compact_thread(&self, mut input: StartTurn) -> Result<(), AdapterError> {
        input.message.text = "/compact".to_owned();
        self.0.start_turn(input).await
    }

    async fn close(&self) {
        if let Some((query, closed)) = self.0.end() {
            self.0.gone(&query, &closed).await;
        }
    }

    async fn force_close(&self) {
        if let Some((query, closed)) = self.0.end() {
            query.kill();
            self.0.gone(&query, &closed).await;
        }
    }
}
