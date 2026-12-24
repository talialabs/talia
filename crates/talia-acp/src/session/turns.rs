//! The calls of a session: turns, steering, Stop, and the threads behind them.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude::prompt::{is_slash_command, text_with_attachments, trim_message_text};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_contracts::OrchestrationV2ProviderThreadStatus as ProviderThreadStatus;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::{
    AdapterError, AdapterEvent, AppContext, AwaitTasks, Disposition, EnsureThread, ForkThread,
    InterruptTurn, RequestResponse, ResumeThread, RollbackThread, RuntimePolicy, SessionFeatures,
    SessionRuntime, StartTurn, SteerTurn, TerminalStatus, ThreadSnapshot, TurnFailure, TurnMessage,
    UnmatchedTasks,
};
use tokio_util::sync::CancellationToken;

use super::background::{Follow, Waker};
use super::emit::{Emit, record};
use super::open::policy_of;
use super::turn::{Ending, PendingSteer, Retry, Turn, native_turn};
use super::updates::amended;
use super::watch::Sent;
use super::{Configured, Shared, State, Told, Undo, native_id};
use crate::error::{AcpError, INTERNAL_ERROR};
use crate::flavor::Queued;
use crate::prompt::{self, FileError, Harness, Instructions, images, note, runtime_instructions};
use crate::runtime::Runtime;
use crate::update::Update;

/// `ACP_STOP_CONFIRM_TIMEOUT_MS`
const STOP: Duration = Duration::from_secs(10);
/// An agent that shuts down can answer `cancelled` just before it is gone.
const EXIT_GRACE: Duration = Duration::from_secs(3);
/// Upstream's words under the names of the servers.
const SKIPPED_SERVERS: &str = "This agent does not accept MCP servers that connect over HTTP, so T3 Code left them out of this session. Local command servers and signed-in servers routed through the Labs MCP gateway still work.";
/// An agent whose own work still runs refuses a prompt; it is sent again.
const BUSY_RETRY: Duration = Duration::from_secs(1);

/// `acpUnfinishedStopMessage`
pub(super) fn unfinished(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "refusal" => {
            "The agent refused this request. The agent's next turn won't include this message or its reply."
        }
        "max_tokens" => "The agent stopped because its reply reached the output token limit.",
        "max_turn_requests" => {
            "The agent stopped because it reached its request limit for this turn."
        }
        _ => return None,
    })
}

fn is_busy(error: &AcpError) -> bool {
    matches!(error, AcpError::Request { message, .. } if message.starts_with("Agent is already processing"))
}

/// What the agent answers a prompt with, when it does.
type Answer = Pin<Box<dyn Future<Output = Result<Value, AcpError>> + Send>>;

/// A prompt, and what the session knows once the agent has read it.
struct Prompt {
    blocks: Vec<Value>,
    /// The `_meta` it is sent with.
    meta: Option<Value>,
    told: Told,
    /// A request of the agent's own that is sent in its place, to compact.
    request: Option<(&'static str, Value)>,
    /// The session it was written for.
    native: String,
}

/// A prompt that was written, and where it stands in its turn.
struct Posted<A> {
    sequence: usize,
    answer: A,
    /// The one before it, and when that one has been dealt with.
    earlier: Option<(i64, CancellationToken)>,
    handled: CancellationToken,
}

/// What a prompt's answer leaves to be done.
enum Next {
    /// The record says the turn failed.
    Hidden,
    MayHold,
    /// The agent is waited for, in case it is shutting down.
    Grace,
}

/// A turn that was just begun.
enum Started<A> {
    Prompted(Option<Posted<A>>),
    /// The agent asked for it: how, whether it had said anything, and the ends
    /// of its replies.
    Woken {
        asked: Option<Waker>,
        said: bool,
        replies: Vec<Vec<Update>>,
    },
}

/// `/compact`, alone (`isCompactionMessage`).
fn is_compaction(message: &TurnMessage) -> bool {
    talia_prims::js::trim(&message.text) == "/compact" && message.attachments.is_empty()
}

/// `/compact`, maybe with words on what to keep (`isCompactCommand`).
fn is_compact_command(message: &TurnMessage) -> bool {
    let text = talia_prims::js::trim(&message.text);
    let after = text.strip_prefix("/compact");
    let alone = |rest: &str| {
        rest.chars()
            .next()
            .is_none_or(talia_prims::js::is_js_whitespace)
    };
    after.is_some_and(alone) && message.attachments.is_empty()
}

impl State {
    /// `reportProviderRetry`
    pub(super) fn retrying(
        &mut self,
        session: &str,
        failure: ProviderFailure,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if self.background.stopped {
            return;
        }
        self.with_turn(out, now, |_, turn, emit| {
            if turn.session != session || turn.interrupted {
                return;
            }
            let before = turn.retry.as_ref();
            turn.retry = Some(Retry {
                retry: ProviderRetry {
                    attempt: before.map_or(0, |it| it.retry.attempt) + 1,
                    max_attempts: None,
                    retry_delay_ms: None,
                },
                started: before.map_or(emit.now, |it| it.started),
                failure,
            });
            turn.show_retry(emit, ItemStatus::Running);
        });
    }

    /// `finalizeTurn`
    pub(super) fn finish(
        &mut self,
        shared: &Shared,
        ending: Ending,
        failure: Option<ProviderFailure>,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let Some(mut turn) = self.turn.take() else {
            return;
        };
        let ending = if turn.interrupted {
            Ending::Interrupted
        } else {
            ending
        };
        let names = self.names.clone();
        let mut emit = Emit {
            names: &names,
            now,
            out,
        };
        if turn.subagents_outlive && matches!(ending, Ending::Interrupted | Ending::Cancelled) {
            let flavor = &shared.adapter.flavor;
            turn.restate_subagent_calls(&mut emit, |call| self.reported(flavor, call));
        }
        self.finish_subagents(&mut emit, &mut turn, ending);
        if shared.adapter.flavor.works_after_prompt() {
            self.keep_idle(&turn, now.epoch_millis());
        }
        match ending {
            Ending::Completed => turn.end_tools(&mut emit, "completed", false),
            Ending::Interrupted | Ending::Cancelled => {
                turn.end_tools(&mut emit, "interrupted", false);
            }
            Ending::Failed => {}
        }
        shared
            .adapter
            .host
            .mcp
            .clear_tool_results(&turn.input.thread_id);
        turn.settle_steers(&mut emit, ending == Ending::Completed);
        turn.close_texts(&mut emit);
        // Of an agent that told nothing of it itself.
        let compacted = ending == Ending::Completed
            && shared.adapter.flavor.compacts()
            && is_compaction(&turn.input.message)
            && turn.compacted(&mut emit);
        if ending == Ending::Completed {
            turn.mark_closing_replies(&mut emit);
            // A summary does not hold the instructions.
            if shared.adapter.flavor.compacts() && is_compact_command(&turn.input.message) {
                self.told.remove(&turn.session);
            }
        }
        // The row of a failed turn says itself what was tried.
        let settled = match ending {
            Ending::Completed => Some(ItemStatus::Completed),
            Ending::Interrupted => Some(ItemStatus::Interrupted),
            Ending::Cancelled => Some(ItemStatus::Cancelled),
            Ending::Failed => None,
        };
        if let Some(status) = settled {
            turn.show_retry(&mut emit, status);
        }
        if let Some(change) = self.selection_changes(&turn.input.thread_id) {
            emit.out.push(change);
        }
        let gemini = shared.adapter.flavor.gemini_usage();
        emit.turn(
            &turn.input.thread_id,
            turn.record(&names, Some((ending, now)), gemini),
        );
        let thread = &turn.input.provider_thread;
        let run = turn.input.run_ordinal;
        if compacted {
            self.usage.remove(&turn.session);
        }
        let mut changes = self.thread_state(&turn.session, thread);
        if compacted {
            changes["contextUsage"] = Value::Null;
        }
        changes["status"] = json!("active");
        changes["lastRunOrdinal"] = json!(run);
        if let Some(list) = self.list_at_end(&turn, ending == Ending::Completed) {
            changes["pendingBackgroundTasks"] = list;
        }
        if thread.first_run_ordinal.is_none() {
            changes["firstRunOrdinal"] = json!(run);
        }
        changes["updatedAt"] = json!(now);
        let thread = amended(&names.driver, thread, changes);
        self.threads.insert(turn.session.clone(), thread.clone());
        emit.thread(thread, false);
        let status = match ending {
            Ending::Completed => TerminalStatus::Completed { reason: None },
            Ending::Interrupted => TerminalStatus::Interrupted { reason: None },
            Ending::Cancelled => TerminalStatus::Cancelled { reason: None },
            Ending::Failed => TerminalStatus::Failed(Box::new(TurnFailure {
                failure: failure.unwrap_or_else(|| {
                    let class = Some(FailureClass::ProviderError);
                    provider_failure(FailureInput {
                        class,
                        ..FailureInput::default()
                    })
                }),
                item_ordinal: turn.ordinal(&format!("terminal-failure:{}", turn.id)),
                item_id: None,
                rate_limited: None,
                model_cooldown: None,
                retry: turn.retry.as_ref().map(|it| it.retry.clone()),
                retry_started_at: turn.retry.as_ref().map(|it| it.started),
                child_turns_continue: self.work.follows
                    && (self.active.as_deref())
                        .is_some_and(|root| self.work.children.work_below(root)),
            })),
        };
        out.push(AdapterEvent::TurnTerminal {
            provider_thread: turn.input.provider_thread.id.clone(),
            turn: turn.id.clone(),
            run_ordinal: run,
            status,
            disposition: if turn.broken {
                Disposition::Broken
            } else {
                Disposition::Reusable
            },
            prompt_dropped: false,
            retained_requests: None,
        });
        self.cancel_requests(out, now);
        self.report_phase(None, out, now);
        self.turn_over.cancel();
        if shared.adapter.flavor.works_after_prompt() {
            self.release(turn);
        } else {
            self.keep_for_children(turn, ending == Ending::Completed);
        }
    }

    /// What is known of a native session, as fields of its thread.
    fn thread_state(&self, session: &str, thread: &ProviderThread) -> Value {
        let thread = serde_json::to_value(thread).unwrap_or_default();
        let known = |key: &str| thread.get(key).cloned().unwrap_or(Value::Null);
        let usage = self.usage.get(session).cloned();
        let metadata = self.metadata.get(session).map(|metadata| json!(metadata));
        json!({
            "providerSessionId": self.session.id,
            "contextUsage": usage.unwrap_or_else(|| known("contextUsage")),
            "nativeMetadata": metadata.unwrap_or_else(|| known("nativeMetadata")),
        })
    }

    /// The process is gone with the turn's prompt answered.
    pub(super) fn fail_held(
        &mut self,
        shared: &Shared,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        self.with_turn(out, now, |_, turn, emit| {
            turn.subagents_end = true;
            turn.end_tools(emit, "failed", false)
        });
        let failure = provider_failure(FailureInput {
            class: Some(FailureClass::TransportError),
            ..FailureInput::default()
        });
        self.finish(shared, Ending::Failed, Some(failure), out, now);
    }

    fn is_running(&self, turn: &ProviderTurnId) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|running| &running.id == turn)
    }

    /// Counts a prompt into the running turn and writes it. Under one lock
    /// with the caller's check, so that the turn cannot end in between and
    /// leave a message taken as sent that never was.
    fn post(
        &mut self,
        runtime: &Arc<Runtime>,
        turn: &ProviderTurnId,
        prompt: &Prompt,
        sent: Sent,
        now: i64,
        steered: bool,
    ) -> Option<Posted<impl Future<Output = Result<Value, AcpError>> + Send + use<>>> {
        let running = self.turn.as_mut().filter(|running| &running.id == turn)?;
        running.prompts += 1;
        running.posted = now;
        running.offered.extend(prompt.told.notes.clone());
        running.held.unsettle();
        let sequence = running.prompts;
        running.held.watched.sent(sequence, sent, now, steered);
        let handled = CancellationToken::new();
        let (id, answer): (i64, Answer) = match &prompt.request {
            Some((method, params)) => {
                let (id, answer) = runtime.prompt_by_request(method, params.clone());
                (id, Box::pin(answer))
            }
            None => {
                let (id, answer) = runtime.prompt_with(prompt.blocks.clone(), prompt.meta.clone());
                (id, Box::pin(answer))
            }
        };
        let earlier = running.newest.replace((id, handled.clone()));
        Some(Posted {
            sequence: running.prompts,
            answer,
            earlier,
            handled,
        })
    }
}

impl Shared {
    fn failure(&self, error: &AcpError) -> ProviderFailure {
        let class = Some(FailureClass::ProviderError);
        let code = self.adapter.flavor.failure_code(error);
        let cause = self.cause(error.clone());
        provider_failure(FailureInput {
            cause: Some(&*cause),
            class,
            code: code.map(|(code, _)| code),
            retryable: code.map(|(_, retryable)| retryable),
            ..FailureInput::default()
        })
    }

    /// Starts the agent again when the last turn or its process asked for it.
    async fn revive(self: &Arc<Self>) -> Result<(), AcpError> {
        let live = {
            let mut state = self.lock();
            let live = !state.restart;
            state
                .runtime
                .take_if(|runtime| !live || runtime.is_closed())
        };
        if let Some(old) = live {
            self.update(|state, out, now| {
                state.end_released(out, now, "failed");
                state.forget_background(out, now);
            });
            old.kill();
            old.gone().await;
            self.end_terminals(false).await;
        }
        if self.runtime().is_some() {
            return Ok(());
        }
        self.update(|state, out, now| {
            state.restart = true;
            state.report_phase(Some("launch"), out, now);
        });
        let shown = Undo::new(|| self.update(|state, out, now| state.report_phase(None, out, now)));
        self.launch().await?;
        // As upstream: a new process begins with a session of its own, and the
        // thread's is reopened in it. One that never had it is not kept.
        self.lock().restart = true;
        let runtime = self.runtime().ok_or(AcpError::Ended)?;
        let meta = self.adapter.flavor.session_meta(&runtime.initialized());
        runtime.open(None, meta).await?;
        self.lock().restart = false;
        // The reopening reports what is next.
        shown.off();
        Ok(())
    }

    /// Makes `native` the active session and sets it up as asked.
    async fn prepare(
        self: &Arc<Self>,
        native: &str,
        selection: &ModelSelection,
        policy: &RuntimePolicy,
    ) -> Result<(), AcpError> {
        // Of an agent that is not running nothing but its start is known, so
        // it is asked again once it has greeted.
        self.permitted(policy).await?;
        self.revive().await?;
        self.permitted(policy).await?;
        let active = self.lock().active.as_deref() == Some(native);
        // A session that was just reopened and could not be set up, or whose
        // setting up was given up, is reopened again the next time.
        let unready = Undo::new(|| {
            if !active {
                self.lock().active = None;
            }
        });
        if !active {
            self.activate(Some(native)).await?;
        }
        let wanted = Configured {
            selection: selection.clone(),
            interaction: policy.interaction_mode,
            runtime_mode: policy.runtime_mode,
        };
        let configured = self.lock().configured.as_ref() == Some(&wanted);
        if !configured {
            self.configure(selection, policy).await?;
        }
        unready.off();
        Ok(())
    }

    /// The protocol's blocks for a message (`resolvePromptParts`). `turn` is
    /// `None` for a message sent into a running turn, which carries no
    /// instructions.
    async fn compose(
        &self,
        native: &str,
        message: &TurnMessage,
        notes: &[AppContext],
        turn: Option<&StartTurn>,
    ) -> Result<Prompt, AdapterError> {
        let flavor = &self.adapter.flavor;
        let dir = self.adapter.host.attachments_dir.clone();
        let rewritten = turn.and_then(|_| flavor.rewrite_text(&message.text));
        let said = rewritten.as_ref().unwrap_or(&message.text);
        let text = text_with_attachments(said, &message.attachments, &dir);
        let command = is_slash_command(talia_prims::js::trim_start(said));
        let runtime = self.runtime();
        let initialized = runtime
            .as_ref()
            .map(|it| it.initialized())
            .unwrap_or_default();
        let mut told = self.lock().told.get(native).cloned().unwrap_or_default();

        let session = self.adapter.host.mcp.read(&self.input.thread_id);
        let plan = turn.is_some_and(|turn| {
            turn.runtime_policy.interaction_mode == ProviderInteractionMode::Plan
        });
        let proxy = flavor.tool_exposure() == Some("deferred-proxy");
        let instructions = Instructions::of(plan, session.as_deref(), proxy);
        let mut wrapped = text.clone();
        if turn.is_some() && !command && told.wrap.as_ref() != Some(&instructions) {
            wrapped = instructions.wrap(&text);
            told.wrap = Some(instructions);
        }
        let attachments = message.attachments.clone();
        let own =
            flavor.prompt_with_files(&wrapped, &prompt::files(&attachments, &dir), &initialized);
        let mut blocks = match own {
            Some(blocks) => blocks.map_err(|error| self.protocol_of(error))?,
            None => {
                // Nothing to read without them: the message then waits for no disk.
                let images = match attachments.is_empty() {
                    true => Ok(Ok(Vec::new())),
                    false => tokio::task::spawn_blocking(move || images(&attachments, &dir)).await,
                };
                let images = images.map_err(|error| {
                    self.adapter
                        .protocol(format!("Failed to read attachments: {error}"))
                })?;
                let images = images.map_err(|error| AdapterError::Protocol {
                    driver: self.adapter.driver.clone(),
                    detail: error.to_string(),
                    reason: matches!(error, FileError::Unreadable { .. })
                        .then_some("attachment_unreadable"),
                    payload: None,
                    cause: None,
                })?;
                let text = if turn.is_some() {
                    trim_message_text(&wrapped)
                } else {
                    &wrapped
                };
                let text = (!text.is_empty()).then(|| json!({"type": "text", "text": text}));
                text.into_iter().chain(images).collect()
            }
        };
        if blocks.is_empty() {
            return Err(self
                .adapter
                .protocol("ACP turn requires non-empty text or attachments"));
        }
        if !command {
            let unsent = notes
                .iter()
                .filter(|entry| told.notes.get(&entry.key) != Some(&entry.text));
            let unsent: Vec<&AppContext> = unsent.collect();
            blocks.splice(
                0..0,
                unsent
                    .iter()
                    .map(|entry| json!({"type": "text", "text": note(entry)})),
            );
            let sent = unsent
                .into_iter()
                .map(|entry| (entry.key.clone(), entry.text.clone()));
            let sent: Vec<_> = sent.collect();
            told.notes.extend(sent);
        }
        if let Some(turn) = turn.filter(|_| !command) {
            let options = runtime
                .map(|runtime| runtime.config_options())
                .unwrap_or_default();
            let effort = options
                .iter()
                .find(|option| option["type"] == "select" && option["category"] == "thought_level");
            let feedback = turn.agent_feedback.as_deref().filter(|_| session.is_some());
            let runtime = runtime_instructions(Harness {
                name: flavor.harness(),
                model: &turn.model_selection.model,
                effort: effort.and_then(|option| option["currentValue"].as_str()),
                feedback: feedback.unwrap_or("off"),
                linking: !flavor.session_carries_linking(&initialized),
                policy: Some(&turn.runtime_policy),
            });
            if told.runtime.as_ref() != Some(&runtime) {
                blocks.push(json!({"type": "text", "text": runtime}));
                told.runtime = Some(runtime);
            }
        }
        Ok(Prompt {
            blocks,
            meta: None,
            told,
            request: None,
            native: native.to_owned(),
        })
    }

    pub(super) fn protocol_of(&self, error: AcpError) -> AdapterError {
        AdapterError::Protocol {
            driver: self.adapter.driver.clone(),
            detail: error.to_string(),
            reason: None,
            payload: None,
            cause: Some(self.cause(error)),
        }
    }

    /// An agent can take cut-off work up again by itself when its session is
    /// reopened, without the thread's tools. A turn that continues that work
    /// cancels it first, unless a subagent is still at work, and only the first
    /// prompt after the reopening can.
    async fn cancel_resumed_work(&self, native: &str, input: &StartTurn) {
        let fresh = self.lock().unprompted.take_if(|id| *id == native);
        if fresh.is_none()
            || !self.adapter.flavor.cancels_resumed_work()
            || input.restart_continuation_of.is_none()
        {
            return;
        }
        // A cancel ends every subagent: one that still works keeps its work.
        let outliving = self.adapter.flavor.outliving_subagents(native).await;
        if outliving.iter().any(|child| !child.parked) {
            return;
        }
        if let Some(runtime) = self.runtime()
            && let Err(error) = runtime.cancel().await
        {
            tracing::warn!(%error, "an ACP agent did not cancel what it resumed");
        }
    }

    /// Stops a turn of an earlier run that is still open here. The runs of a
    /// thread follow each other, so nobody waits for that turn any more: a Stop
    /// can end a run before the server has read that its turn began. Upstream
    /// refuses the new turn then; here the thread goes on.
    async fn end_orphan(self: &Arc<Self>, input: &StartTurn) {
        let message = &input.message;
        if message.created_by == "agent" && message.creation_source == "provider" {
            return;
        }
        let orphan = self.lock().turn.as_ref().and_then(|turn| {
            let earlier =
                turn.input.thread_id == input.thread_id && turn.input.run_id != input.run_id;
            earlier.then(|| InterruptTurn {
                provider_thread: turn.input.provider_thread.clone(),
                provider_turn_id: turn.id.clone(),
                request_runtime_restart: false,
            })
        });
        let Some(orphan) = orphan else {
            return;
        };
        let turn = &orphan.provider_turn_id;
        tracing::warn!(%turn, "an ACP agent still had the turn of an earlier run; it is stopped");
        if let Err(error) = self.end_turn(orphan).await {
            // The agent is started anew for the next prompt.
            tracing::warn!(%error, "the turn of an earlier run did not stop");
        }
    }

    /// `startTurn`
    async fn start(self: &Arc<Self>, input: StartTurn) -> Result<(), AdapterError> {
        let _transition = self.transitions.lock().await;
        self.end_orphan(&input).await;
        if let Some(running) = self.lock().turn.as_ref().map(|turn| turn.id.clone()) {
            return Err(AdapterError::Protocol {
                driver: self.adapter.driver.clone(),
                detail: format!("ACP provider turn {running} is still active"),
                reason: Some("previous_turn_active"),
                payload: None,
                cause: None,
            });
        }
        let refused = |cause| AdapterError::TurnStart {
            driver: self.adapter.driver.clone(),
            thread: input.thread_id.clone(),
            provider_thread: input.provider_thread.id.clone(),
            run: input.run_id.clone(),
            refused_before_prompt: false,
            cause: Some(cause),
        };
        let Some(native) = native_id(&input.provider_thread).map(str::to_owned) else {
            return Err(refused(Arc::new(
                self.adapter.protocol(no_native(&input.provider_thread)),
            )));
        };
        let (selection, policy) = (&input.model_selection, &input.runtime_policy);
        let prepared = self.prepare(&native, selection, policy).await;
        prepared.map_err(|error| {
            let unasked = matches!(error, AcpError::Refused(_));
            let mut error = refused(self.cause(error));
            if let AdapterError::TurnStart {
                refused_before_prompt,
                ..
            } = &mut error
            {
                *refused_before_prompt = unasked;
            }
            error
        })?;
        // The agent may have dropped the model since it was set.
        if let Some(runtime) = self.runtime() {
            let checked = self.adapter.flavor.check_model(&runtime, selection);
            checked.map_err(|error| {
                let mut error = refused(self.cause(error));
                if let AdapterError::TurnStart {
                    refused_before_prompt,
                    ..
                } = &mut error
                {
                    *refused_before_prompt = true;
                }
                error
            })?;
        }
        let message = &input.message;
        // Asked after the session is open: a reopened one lists its own.
        if self.adapter.flavor.compacts_by_command() && is_compaction(message) {
            let offered = match self.runtime() {
                Some(runtime) => runtime.offers_command("compact").await,
                None => false,
            };
            if !offered {
                return Err(AdapterError::CompactionUnsupported {
                    driver: self.adapter.driver.clone(),
                    thread: input.provider_thread.id.clone(),
                });
            }
        }
        let compaction = self.adapter.flavor.compaction();
        let compaction = compaction.filter(|_| is_compaction(message));
        if let Some(compaction) = compaction {
            let initialized = self.runtime().map(|it| it.initialized());
            if !compaction.supported(&initialized.unwrap_or_default()) {
                return Err(AdapterError::CompactionUnsupported {
                    driver: self.adapter.driver.clone(),
                    thread: input.provider_thread.id.clone(),
                });
            }
        }
        let by_agent = message.created_by == "agent";
        let works = self.adapter.flavor.works_after_prompt();
        let wakes = self.adapter.flavor.wakes_after_turn() || self.lock().work.follows;
        // The agent went on by itself: its turn takes what it said and sends
        // nothing (`acpIsProviderContinuationMessage`).
        let wake = wakes && by_agent && message.creation_source == "provider";
        // A turn the app sends to report on another thread.
        let apps_own = by_agent && message.creation_source == "server";
        let prompt = if wake {
            None
        } else if let Some(compaction) = compaction {
            Some(Prompt {
                blocks: Vec::new(),
                meta: None,
                told: Told::default(),
                request: Some(compaction.request(&native)),
                native: native.clone(),
            })
        } else {
            let prompt = self
                .compose(&native, message, &input.app_context, Some(&input))
                .await;
            let prompt = prompt.map_err(|error| refused(Arc::new(error)))?;
            self.cancel_resumed_work(&native, &input).await;
            Some(prompt)
        };

        let runtime = self
            .runtime()
            .ok_or_else(|| refused(Arc::new(AcpError::Ended)))?;
        // Before the state is locked, as the rewrite's lock asks.
        if !wake {
            self.rewritten(|rewrite| rewrite.prompted());
        }
        let sent = match &prompt {
            Some(_) => self.before_prompt(&native, false).await,
            None => Sent::default(),
        };
        let started = self.update(|state, out, now| {
            if self.ended.is_cancelled() {
                return None;
            }
            state.names.scoped = scoped(&input.provider_thread);
            state.policy = policy_of(policy);
            state.turn_over = tokio_util::sync::CancellationToken::new();
            state.elicitations = 0;
            state.background.stopped = false;
            let route = (input.thread_id.clone(), input.provider_thread.id.clone());
            state.background.route = Some(route);
            let names = state.names.clone();
            let id = names.turn(&native_turn(&native, input.provider_turn_ordinal));
            let boundary = self.adapter.flavor.steer_boundary();
            let mcp = Arc::clone(&self.adapter.host.mcp);
            let mut turn = Turn::new(
                input.clone(),
                id.clone(),
                native.clone(),
                now,
                boundary,
                mcp,
            );
            turn.subagents_outlive = self.adapter.flavor.subagents_outlive_turns();
            turn.inherited_subagents = std::mem::take(&mut state.work.children.left_working);
            turn.cancel_check = self.adapter.flavor.cancel_check();
            turn.outgoing = prompt
                .as_ref()
                .map(|prompt| Value::Array(prompt.blocks.clone()));
            let mut emit = Emit {
                names: &names,
                now,
                out,
            };
            emit.turn(&input.thread_id, turn.record(&names, None, false));
            for subagent in &mut state.carried {
                subagent.show_end(&mut emit);
            }
            let mut changes = state.thread_state(&native, &input.provider_thread);
            changes["status"] = json!("active");
            changes["updatedAt"] = json!(now);
            if let Some(list) = state.list_at_start(&native, &input.provider_thread) {
                changes["pendingBackgroundTasks"] = list;
            }
            let thread = amended(&names.driver, &input.provider_thread, changes);
            let metadata = serde_json::to_value(&thread.native_metadata).unwrap_or_default();
            if let Value::Object(metadata) = metadata {
                state.metadata.insert(native.clone(), metadata);
            }
            state.threads.insert(native.clone(), thread.clone());
            emit.thread(thread, false);
            // Said once, and again when other servers are left out.
            let skipped = runtime.skipped_mcp_servers().join(", ");
            let said = state.skipped_servers.get(&native);
            if said.map_or("", String::as_str) != skipped {
                if !skipped.is_empty() {
                    let title = format!("MCP servers skipped: {skipped}");
                    turn.notice(&mut emit, "warning", &title, Some(SKIPPED_SERVERS));
                }
                state.skipped_servers.insert(native.clone(), skipped);
            }
            state.turn = Some(turn);
            state.sync_children(&self.adapter.flavor, out, now);
            let started = match &prompt {
                Some(prompt) => {
                    if !apps_own {
                        state.drop_wake();
                    }
                    let at = now.epoch_millis();
                    Started::Prompted(state.post(&runtime, &id, prompt, sent, at, false))
                }
                None => self.replay(state, &native, out, now),
            };
            Some((id, started, state.take_waiting()))
        });
        let Some((id, started, waiting)) = started else {
            return Err(refused(Arc::new(AcpError::Ended)));
        };
        for (runtime, request, method, params) in waiting {
            self.asked(&runtime, request, &method, params);
        }
        match started {
            Started::Prompted(posted) => {
                let looks = works && self.lock().has_idle(&native);
                let shared = Arc::clone(self);
                let after = async move {
                    if looks {
                        shared.reconcile(false).await;
                    }
                    if let (Some(prompt), Some(posted)) = (prompt, posted) {
                        shared.follow(&runtime, id, prompt, posted);
                    }
                };
                // A task of its own when it waits: a Stop can give up this
                // start, and the prompt's answer must still be followed, or
                // the turn never ends.
                if looks {
                    let _ = tokio::spawn(after).await;
                } else {
                    after.await;
                }
            }
            Started::Woken {
                asked,
                said,
                replies,
            } => {
                self.reconcile(true).await;
                self.update(|state, out, now| {
                    for updates in replies {
                        state.session_state(&native, updates, out, now);
                    }
                    let flavor = &self.adapter.flavor;
                    let running = state.turn.as_mut().filter(|turn| turn.id == id);
                    let Some(turn) = running.filter(|turn| !turn.interrupted) else {
                        return;
                    };
                    if state.work.follows {
                        state.woken_by_work(self, out, now);
                        return;
                    }
                    if !flavor.works_after_prompt() {
                        state.woken(self, said, out, now);
                        return;
                    }
                    let now_millis = now.epoch_millis();
                    turn.held.quiet_since(now_millis);
                    if !said && asked.is_none() {
                        state.finish(self, Ending::Completed, None, out, now);
                        return;
                    }
                    // A reply that is asked for and has said nothing yet ends
                    // with its usage. A sleeping subagent's waking has none.
                    if !said && asked != Some(Waker::Worker) && flavor.reply_ends_with_usage() {
                        turn.held.reply_open = true;
                    }
                    state.rearm(flavor, now_millis);
                });
            }
        }
        Ok(())
    }

    /// Gives a turn the agent asked for what it said before the turn began.
    fn replay<A>(
        &self,
        state: &mut State,
        native: &str,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> Started<A> {
        let (asked, buffered) = state.take_wake(native);
        let flavor = &self.adapter.flavor;
        let random = &*self.adapter.host.random;
        let mut replies = Vec::new();
        let live = state.work.now();
        for params in &buffered {
            if let Some(Follow::ReplyEnded { updates, .. }) =
                state.update(flavor, native, params, out, now, random)
            {
                replies.push(updates);
            }
        }
        // What was said then is not what holds now.
        state.work.restore(live);
        if let Some(turn) = state.turn.as_mut() {
            turn.held.settled = Some(Ending::Completed);
        }
        Started::Woken {
            asked,
            said: !buffered.is_empty(),
            replies,
        }
    }

    /// Follows a prompt to its answer (`followPrompt`).
    fn follow(
        self: &Arc<Self>,
        runtime: &Arc<Runtime>,
        turn: ProviderTurnId,
        prompt: Prompt,
        posted: Posted<impl Future<Output = Result<Value, AcpError>> + Send + 'static>,
    ) {
        let Posted {
            sequence,
            answer,
            earlier,
            handled,
        } = posted;
        let shared = Arc::clone(self);
        let runtime = Arc::clone(runtime);
        tokio::spawn(async move {
            let mut answer = answer.await;
            while prompt.request.is_none()
                && answer.as_ref().is_err_and(is_busy)
                && shared.is_current(&turn, sequence)
            {
                shared.adapter.host.env.clock.sleep(BUSY_RETRY).await;
                if !shared.is_current(&turn, sequence) {
                    break;
                }
                let again = runtime.prompt_with(prompt.blocks.clone(), prompt.meta.clone());
                answer = again.1.await;
            }
            // The agent can answer both prompts of a steered turn at once.
            if let Some((earlier, dealt_with)) = earlier
                && !runtime.waits_for(earlier)
            {
                dealt_with.cancelled().await;
            }
            let handled = handled.drop_guard();
            // A compaction by request ends as a prompt that ended its turn.
            let compaction = shared.adapter.flavor.compaction();
            if let Some(compaction) = compaction.filter(|_| prompt.request.is_some()) {
                answer = answer
                    .and_then(|answer| compaction.compacted(&answer))
                    .map(|()| json!({"stopReason": "end_turn"}));
            }
            match answer {
                Ok(answer) => {
                    let sent = (prompt.native, prompt.told);
                    let given_up = shared
                        .answered(&runtime, &turn, sequence, sent, &answer)
                        .await;
                    if given_up {
                        // The next prompt's answer does not wait for this.
                        drop(handled);
                        shared.await_exit(&runtime, &turn, sequence).await;
                    }
                }
                Err(error) => shared.failed(&turn, sequence, &error).await,
            }
        });
    }

    /// Whether the turn still waits for this prompt.
    fn is_current(&self, turn: &ProviderTurnId, sequence: usize) -> bool {
        let state = self.lock();
        let running = state.turn.as_ref().filter(|running| &running.id == turn);
        running.is_some_and(|running| running.prompts == sequence && !running.interrupted)
    }

    async fn answered(
        self: &Arc<Self>,
        runtime: &Runtime,
        id: &ProviderTurnId,
        sequence: usize,
        (native, told): (String, Told),
        answer: &Value,
    ) -> bool {
        let reason = answer["stopReason"].as_str().unwrap_or("end_turn");
        let works = self.adapter.flavor.works_after_prompt();
        // Before anything is waited for: the watchdog is done with this prompt.
        let (ends_badly, stopped) = {
            let mut state = self.lock();
            let turn = state.turn.as_mut().filter(|turn| &turn.id == id);
            turn.map_or((false, false), |turn| {
                turn.held.watched.answered(sequence);
                let failed = reason == "error" || unfinished(reason).is_some();
                let badly = turn.prompts == sequence && (turn.interrupted || failed);
                (badly, turn.interrupted)
            })
        };
        // Stop has read the model already, and gives the turn little time to end.
        if !stopped {
            self.note_model(id).await;
        }
        let fault = self.outcome(id, sequence, reason).await;
        if ends_badly {
            self.close_transcripts(id).await;
        }
        let next = self.update(|state, out, now| {
            let running = state.is_running(id);
            let kept = !matches!(reason, "cancelled" | "refusal" | "error");
            let live = state.runtime.as_ref().is_some_and(|live| !live.is_closed());
            // A turn that ended on the agent's word ends before the answer.
            let same = (state.runtime.as_ref())
                .is_some_and(|live| std::ptr::eq(Arc::as_ptr(live), runtime) && !live.is_closed());
            if !running && kept && same {
                state.remember_told(&native, told);
                return None;
            }
            let turn = state.turn.as_mut().filter(|_| running)?;
            if !state.work.follows {
                turn.add_usage(answer.get("usage"));
            }
            let current = turn.prompts == sequence;
            let interrupted = turn.interrupted;
            if kept && live && !interrupted {
                // A message sent into the turn carried notes only.
                state.remember_told(&native, told);
            }
            // Such an agent says by itself when the turn is over.
            if !current || state.work.follows {
                return None;
            }
            if fault.is_some() && !interrupted {
                return Some(Next::Hidden);
            }
            let ending = if reason == "cancelled" {
                Ending::Cancelled
            } else {
                Ending::Completed
            };
            let failed = self.stop_failure(reason, &answer["error"]);
            if let Some(failure) = failed.filter(|_| !interrupted) {
                state.with_turn(out, now, |_, turn, emit| {
                    turn.subagents_heard = true;
                    turn.end_tools(emit, "failed", false)
                });
                state.finish(self, Ending::Failed, Some(failure), out, now);
            } else if works && !interrupted {
                let turn = state.turn.as_mut()?;
                turn.held.settled = Some(ending);
                return Some(Next::MayHold);
            } else if ending == Ending::Cancelled && !interrupted {
                return Some(Next::Grace);
            } else {
                state.finish(self, Ending::Completed, None, out, now);
            }
            None
        });
        let next = match next {
            Some(Next::MayHold) => self.hold_or_finish(id, sequence).await,
            Some(Next::Hidden) => {
                if let Some(fault) = fault {
                    let steers = self
                        .adapter
                        .flavor
                        .steers_with_prompt(&runtime.initialized());
                    self.hidden_failure(id, sequence, *fault, steers).await;
                }
                None
            }
            next => next,
        };
        // The agent gave the prompt up: nobody stopped this turn.
        next.is_some()
    }

    /// Ends the turn of a prompt the agent gave up by itself, unless the agent
    /// exits: an agent that shuts down may answer `cancelled` just before.
    async fn await_exit(&self, runtime: &Runtime, id: &ProviderTurnId, sequence: usize) {
        let clock = &*self.adapter.host.env.clock;
        let gone = talia_prims::clock::timeout(clock, EXIT_GRACE, runtime.gone())
            .await
            .is_some();
        if gone {
            self.failed(id, sequence, &AcpError::Ended).await;
            return;
        }
        if self.is_current(id, sequence) {
            self.close_transcripts(id).await;
        }
        self.update(|state, out, now| {
            let running = state.turn.as_ref().filter(|turn| &turn.id == id);
            if running.is_some_and(|turn| turn.prompts == sequence) {
                state.finish(self, Ending::Cancelled, None, out, now);
            }
        });
    }

    /// The turn of an agent that goes on after its prompt: it stays open while
    /// something is at work or its reply is not over.
    async fn hold_or_finish(
        self: &Arc<Self>,
        id: &ProviderTurnId,
        sequence: usize,
    ) -> Option<Next> {
        let flavor = &self.adapter.flavor;
        self.reconcile(true).await;
        let asked = {
            let state = self.lock();
            let holds = state.holds(flavor);
            let turn = state.turn.as_ref().filter(|turn| &turn.id == id)?;
            let completed = turn.held.settled == Some(Ending::Completed);
            // Whether the agent's records show a reply it has yet to give.
            let ask = completed && (!holds || !turn.steers.is_empty());
            ask.then(|| turn.session.clone())
        };
        let pending = match asked {
            Some(session) => flavor.has_pending_reply(&session).await,
            None => false,
        };
        if self.runtime().is_none_or(|it| it.is_closed()) {
            self.close_transcripts(id).await;
        }
        self.update(|state, out, now| {
            let holds = state.holds(flavor);
            let turn = state.turn.as_ref().filter(|turn| &turn.id == id)?;
            if turn.prompts != sequence || turn.interrupted {
                return None;
            }
            let ending = turn.held.settled?;
            // An agent that exited right after its answer was told of before
            // there was a turn to fail.
            let gone = state.runtime.as_ref().is_none_or(|it| it.is_closed());
            if (holds || pending) && gone {
                state.fail_held(self, out, now);
            } else if holds || pending {
                state.hold(flavor, pending, out, now);
            } else if ending == Ending::Cancelled {
                return Some(Next::Grace);
            } else {
                state.finish(self, ending, None, out, now);
            }
            None
        })
    }

    /// Keeps what the agent's record says did the turn's work.
    pub(super) async fn note_model(&self, id: &ProviderTurnId) {
        let session = {
            let state = self.lock();
            let turn = state.turn.as_ref().filter(|turn| &turn.id == id);
            turn.map(|turn| turn.session.clone())
        };
        let Some(session) = session else {
            return;
        };
        let read = self.adapter.flavor.executed_model(&session);
        let Some(model) = self.within(read).await else {
            return;
        };
        let mut state = self.lock();
        if let Some(turn) = state.turn.as_mut().filter(|turn| &turn.id == id) {
            turn.executed_model = Some(model);
        }
    }

    async fn failed(&self, id: &ProviderTurnId, sequence: usize, error: &AcpError) {
        let current = {
            let mut state = self.lock();
            let turn = state.turn.as_mut().filter(|turn| &turn.id == id);
            turn.is_some_and(|turn| {
                turn.held.watched.answered(sequence);
                turn.prompts == sequence
            })
        };
        if !current {
            return;
        }
        self.close_transcripts(id).await;
        self.update(|state, out, now| {
            let running = state.turn.as_mut().filter(|turn| &turn.id == id);
            let Some(turn) = running.filter(|turn| turn.prompts == sequence) else {
                return;
            };
            // An agent that answered may still finish what it started.
            let answered = matches!(error, AcpError::Request { .. });
            turn.subagents_end |= !answered;
            if !turn.interrupted {
                tracing::warn!(%error, "an ACP prompt failed");
                state.with_turn(out, now, |_, turn, emit| {
                    turn.end_tools(emit, "failed", answered)
                });
                state.restart |= self.adapter.flavor.restarts_after(error);
            }
            let said = self.adapter.flavor.prompt_failure(error);
            let failure = said.unwrap_or_else(|| self.failure(error));
            state.finish(self, Ending::Failed, Some(failure), out, now);
        });
    }

    /// `steerWithPrompt`. `tracked` for a message of a person: it waits for no
    /// open question, and the thread shows when the agent comes to it. What
    /// the adapter sends by itself (`hidden_failure`) is neither.
    pub(super) async fn steer(
        self: &Arc<Self>,
        input: SteerTurn,
        tracked: bool,
    ) -> Result<(), AdapterError> {
        let (driver, thread) = (&self.adapter.driver, &input.provider_thread.id);
        let id = &input.provider_turn_id;
        let runtime = self.runtime();
        let steers = runtime
            .as_ref()
            .filter(|it| self.adapter.flavor.steers_with_prompt(&it.initialized()));
        let Some(runtime) = steers else {
            return self.steer_natively(input).await;
        };
        let failed = |cause: AdapterError| AdapterError::Steer {
            driver: driver.clone(),
            thread: thread.clone(),
            turn: id.clone(),
            cause: Some(Arc::new(cause)),
        };
        let inactive = || {
            let detail = format!("Provider turn {id} is not active and cannot be steered.");
            failed(self.adapter.protocol(detail))
        };
        let _transition = self.transitions.lock().await;
        let native = {
            let state = self.lock();
            let running = state
                .turn
                .as_ref()
                .filter(|turn| &turn.id == id && !turn.interrupted);
            running
                .map(|turn| turn.session.clone())
                .ok_or_else(inactive)?
        };
        let prompt = self
            .compose(&native, &input.message, &input.app_context, None)
            .await;
        let mut prompt = prompt.map_err(failed)?;
        let settled = !runtime.is_prompting();
        // Once the open prompt is answered, the message is a plain prompt.
        if !settled {
            prompt.meta = self.adapter.flavor.steer_meta();
        }
        let takes = |state: &State| {
            if state
                .turn
                .as_ref()
                .is_none_or(|turn| &turn.id != id || turn.interrupted)
            {
                return Err(inactive());
            }
            if tracked && !state.requests.is_empty() {
                // A question is open: the message would wait behind it.
                return Err(AdapterError::SteerDeclined {
                    driver: driver.clone(),
                    thread: thread.clone(),
                    turn: id.clone(),
                });
            }
            Ok(())
        };
        // The rewrite hears only of a message that is going out, and is told
        // outside the state's lock: so it is asked first, and again below.
        takes(&self.lock())?;
        let sent = self.before_prompt(&native, true).await;
        self.rewritten(|rewrite| rewrite.prompted());
        let posted = self.update(|state, out, now| {
            takes(state)?;
            state.with_turn(out, now, |_, turn, emit| {
                let pending = !turn.steers.is_empty();
                let reply = turn.last_reply().filter(|_| !turn.last_reply_is_final());
                let boundary = turn.boundary.as_mut().filter(|_| tracked);
                let queued = boundary.map_or(Queued::Nothing, |boundary| {
                    boundary.queued(settled, pending, reply.is_some())
                });
                match (queued, reply) {
                    (Queued::FinishReply, Some(reply)) => turn.finish_reply(emit, &reply),
                    (Queued::Defer, _) => {
                        let message = input.message.message_id.clone();
                        let steer = PendingSteer {
                            message: message.clone(),
                            announced: false,
                            sent: true,
                        };
                        turn.steers.push(steer);
                        turn.announce_steer(emit, &message);
                    }
                    _ => {}
                }
            });
            let at = now.epoch_millis();
            let posted = state.post(runtime, id, &prompt, sent, at, true);
            posted.ok_or_else(inactive)
        })?;
        self.follow(runtime, id.clone(), prompt, posted);
        Ok(())
    }

    /// `interruptTurn`: Stop, which asks for the agent to be started anew, or
    /// a message that takes the turn's place.
    async fn interrupt(self: &Arc<Self>, input: InterruptTurn) -> Result<(), AdapterError> {
        let _transition = self.transitions.lock().await;
        self.end_turn(input).await
    }

    /// Why a reason to stop is a failure, if it is one (`stopReasonFailure`
    /// and `idleErrorFailure`). Version 2 says why beside the reason.
    pub(super) fn stop_failure(&self, reason: &str, error: &Value) -> Option<ProviderFailure> {
        let code = error["code"].as_i64().map(|code| code.to_string());
        let (message, code) = match reason {
            "error" => (error["message"].as_str(), code.as_deref()),
            reason => (Some(unfinished(reason)?), Some(reason)),
        };
        let said = (reason == "error").then(|| {
            let code = error["code"].as_i64().unwrap_or(INTERNAL_ERROR);
            let message = message.unwrap_or("Provider turn failed.");
            self.adapter
                .flavor
                .prompt_failure(&AcpError::request(code, message))
        });
        Some(said.flatten().unwrap_or_else(|| {
            provider_failure(FailureInput {
                message,
                code,
                class: Some(FailureClass::ProviderError),
                ..FailureInput::default()
            })
        }))
    }

    /// An agent that says its work is idle with a turn open.
    pub(super) async fn settle_on_idle(self: Arc<Self>) {
        let id = self.lock().turn.as_ref().map(|turn| turn.id.clone());
        let Some(id) = id else {
            return;
        };
        self.note_model(&id).await;
        self.update(|state, out, now| {
            if state.is_running(&id) {
                state.settle_work(&self, out, now);
            }
        });
    }

    /// The caller holds `transitions`.
    async fn end_turn(self: &Arc<Self>, input: InterruptTurn) -> Result<(), AdapterError> {
        let id = &input.provider_turn_id;
        let stops = input.request_runtime_restart;
        let found = self.update(|state, out, now| {
            let turn = state.turn.as_mut().filter(|turn| &turn.id == id)?;
            turn.interrupted = true;
            // Under the same lock: from here on the run starts nothing.
            if stops {
                state.quarantine(out, now);
                self.stop_terminals();
            }
            Some((state.runtime.clone(), state.turn_over.clone()))
        });
        let Some((runtime, over)) = found else {
            tracing::debug!("Stop came after the end of its turn");
            if stops {
                self.stop_settled().await;
            }
            return Ok(());
        };
        self.update(|state, out, now| state.cancel_requests(out, now));
        self.note_model(id).await;
        let prompting = runtime.as_ref().is_some_and(|it| it.is_prompting());
        // Of an agent that says its work, the turn goes on until it says it is
        // idle, prompt or none. Its cancel leaves what it runs alive, so Stop
        // closes the session instead.
        let follows = self.lock().work.follows;
        let closes_instead = follows && stops;
        // A turn the agent asked for has no prompt of its own to be answered;
        // an earlier one may still be held open.
        let unprompted = {
            let state = self.lock();
            let turn = state.turn.as_ref().filter(|turn| &turn.id == id);
            turn.is_some_and(|turn| turn.held.awaits_idle && !follows)
        };
        if (!prompting && !follows) || unprompted || closes_instead {
            // A turn whose prompt is answered ends before the agent is told.
            self.close_transcripts(id).await;
            self.update(|state, out, now| {
                if state.is_running(id) {
                    state.finish(self, Ending::Interrupted, None, out, now);
                }
            });
        }
        // An agent that drops an early cancel is given the time to start.
        let answered = match &runtime {
            Some(runtime) if prompting => !self.still_prompts(runtime, id).await,
            _ => false,
        };
        let stopped = match &runtime {
            _ if answered => true,
            // Also with the prompt answered: the cancel ends the commands the
            // agent still runs. A message that takes the turn's place leaves
            // them alone.
            Some(runtime) if (prompting || stops || follows) && !closes_instead => {
                // An agent that does not stop is ended by this, after a time
                // of its own. That failure ends the prompts, and with them
                // the turn.
                if let Err(error) = runtime.cancel().await {
                    tracing::warn!(%error, "an ACP agent did not stop its prompt");
                }
                let clock = &*self.adapter.host.env.clock;
                let over = talia_prims::clock::timeout(clock, STOP, over.cancelled());
                over.await.is_some()
            }
            _ => true,
        };
        if stopped {
            self.close_transcripts(id).await;
        }
        self.update(|state, out, now| {
            if stopped && state.is_running(id) {
                state.finish(self, Ending::Interrupted, None, out, now);
            }
        });
        // What the agent runs on its own ends with its process. As upstream,
        // the restart is marked only once the cancel has returned: a turn that
        // ends before that says nothing of it.
        let flavor = &self.adapter.flavor;
        let closes = stopped && stops && (follows || flavor.closes_session_on_stop());
        if !stopped || closes || (flavor.restarts_after_interrupt() && stops) {
            self.update(|state, out, now| {
                state.restart = true;
                state.forget_background(out, now);
                state.report_phase(None, out, now);
            });
        }
        // A closed session takes no prompts: the next turn opens it again in a
        // new process. The turn has ended as stopped already, so an agent that
        // does not close it is ended, with what it runs.
        if closes
            && let Some(runtime) = &runtime
            && !runtime.close_session().await
        {
            tracing::warn!("an ACP agent did not close its session on Stop; it is stopped");
            runtime.kill();
            runtime.gone().await;
        }
        if stopped {
            return Ok(());
        }
        Err(AdapterError::InterruptTimeout {
            driver: self.adapter.driver.clone(),
            thread: input.provider_thread.id,
            turn: input.provider_turn_id,
            timeout_ms: 10_000,
        })
    }

    /// Stop after the turn ended: what still works runs in the agent's process,
    /// so that is ended (`clearSettledBackgroundWork`). What talia runs for the
    /// agent is ended also without that, and nothing begins before the next turn.
    async fn stop_settled(self: &Arc<Self>) {
        let mut follows = false;
        let runtime = self.update(|state, out, now| {
            if state.turn.is_some() {
                return None;
            }
            if !state.has_background_work() {
                if state.offered_terminals {
                    state.quarantine(out, now);
                    self.stop_terminals();
                }
                return None;
            }
            self.stop_terminals();
            follows = state.work.follows;
            state.quarantine(out, now);
            state.restart = true;
            state.report_phase(None, out, now);
            state.runtime.take()
        });
        if let Some(runtime) = runtime {
            if follows && !runtime.close_session().await {
                tracing::warn!("an ACP agent did not close its session on Stop; it is stopped");
            }
            runtime.kill();
            runtime.gone().await;
            self.end_terminals(false).await;
        }
    }

    /// The record of a thread for a native session (`makeProviderThread`).
    fn thread(&self, native: &str, thread: &ThreadId) -> Result<ProviderThread, AdapterError> {
        let state = self.lock();
        let driver = &self.adapter.driver;
        let now = self.adapter.host.env.now();
        let scoped = state.names.scoped;
        record(
            driver,
            json!({
                "id": derive::provider_thread(driver, Some(&self.adapter.id), native),
                "driver": driver,
                "providerInstanceId": self.adapter.id,
                "providerSessionId": state.session.id,
                "appThreadId": thread,
                "ownerNodeId": null,
                "nativeThreadRef": state.names.native(native, "strong"),
                "nativeConversationHeadRef": null,
                "status": "idle",
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "forkedFrom": null,
                "contextUsage": state.usage.get(native),
                "nativeMetadata": scoped.then(|| json!({"itemIdentityVersion": 2})),
                "createdAt": now,
                "updatedAt": now,
            }),
        )
    }

    /// Opens a native session without history (`startFreshSession`).
    async fn fresh(self: &Arc<Self>) -> Result<String, AcpError> {
        self.revive().await?;
        let native = self.activate(None).await?;
        self.lock().names.scoped = true;
        let configured = {
            let (selection, policy) = (&self.input.model_selection, &self.input.runtime_policy);
            self.configure(selection, policy).await
        };
        configured.map(|()| native)
    }

    async fn ensure(
        self: &Arc<Self>,
        input: &EnsureThread,
    ) -> Result<ProviderThread, AdapterError> {
        let _transition = self.transitions.lock().await;
        if input.force_new {
            let busy = {
                let state = self.lock();
                let wakes = self.adapter.flavor.wakes_after_turn() || state.work.follows;
                state.turn.is_some() || (wakes && state.has_background_work())
            };
            if busy {
                return Err(self.adapter.protocol(
                    "Cannot replace ACP session while a turn or background work is active",
                ));
            }
            self.fresh()
                .await
                .map_err(|error| self.protocol_of(error))?;
        }
        let Some(native) = self.lock().active.clone() else {
            return Err(self
                .adapter
                .protocol("ACP runtime did not produce a session id"));
        };
        let mut thread = self.thread(&native, &input.thread_id)?;
        if input.force_new
            && let Some(existing) = &input.existing
        {
            thread.id = existing.id.clone();
        }
        self.lock().threads.insert(native, thread.clone());
        Ok(thread)
    }

    async fn resume(self: &Arc<Self>, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let thread = &input.provider_thread;
        if thread.status == ProviderThreadStatus::Error {
            // A broken turn left the history unusable; the caller starts over.
            return Err(self
                .adapter
                .protocol("The native session history is unusable."));
        }
        let Some(native) = native_id(thread) else {
            return Err(self.adapter.protocol(no_native(thread)));
        };
        let _transition = self.transitions.lock().await;
        self.lock().names.scoped = scoped(thread);
        if let Some(policy) = &input.runtime_policy {
            let allowed = self.permitted(policy).await;
            allowed.map_err(|error| self.protocol_of(error))?;
        }
        self.revive()
            .await
            .map_err(|error| self.protocol_of(error))?;
        let active = self.lock().active.as_deref() == Some(native);
        if !active {
            let selection = input
                .model_selection
                .as_ref()
                .unwrap_or(&self.input.model_selection);
            let policy = input
                .runtime_policy
                .as_ref()
                .unwrap_or(&self.input.runtime_policy);
            self.prepare(native, selection, policy)
                .await
                .map_err(|error| self.protocol_of(error))?;
        }
        Ok(self.idle(thread))
    }

    fn idle(&self, thread: &ProviderThread) -> ProviderThread {
        let changes = json!({
            "providerSessionId": self.opened.id,
            "status": "idle",
            "updatedAt": self.adapter.host.env.now(),
        });
        amended(&self.adapter.driver, thread, changes)
    }

    async fn snapshot(
        self: &Arc<Self>,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let _transition = self.transitions.lock().await;
        let Some(native) = native_id(thread) else {
            return Err(self.adapter.protocol(no_native(thread)));
        };
        self.lock().names.scoped = scoped(thread);
        self.revive()
            .await
            .map_err(|error| self.protocol_of(error))?;
        let active = self.lock().active.as_deref() == Some(native);
        if !active {
            self.activate(Some(native))
                .await
                .map_err(|error| self.protocol_of(error))?;
        }
        let messages = {
            let state = self.lock();
            let thread = thread
                .app_thread_id
                .as_ref()
                .unwrap_or(&self.input.thread_id);
            state.history.messages(&state.names, native, thread)
        };
        Ok(ThreadSnapshot {
            provider_thread: self.idle(thread),
            messages,
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: Some(json!({"protocol": "acp.ndjson-jsonrpc", "sessionId": native})),
        })
    }

    /// An agent cannot take turns back: the thread goes on in a new session,
    /// and the caller hands it what is left (`rollbackThread`).
    async fn rollback(
        self: &Arc<Self>,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let _transition = self.transitions.lock().await;
        if let Some(running) = self.lock().turn.as_ref().map(|turn| turn.id.clone()) {
            return Err(self.adapter.protocol(format!(
                "Cannot roll back ACP provider thread {} while turn {running} is active",
                thread.id
            )));
        }
        let native = match self.fresh().await {
            Ok(native) => native,
            Err(_) => self
                .fresh()
                .await
                .map_err(|error| self.protocol_of(error))?,
        };
        let mut metadata = serde_json::to_value(&thread.native_metadata).unwrap_or_default();
        if !metadata.is_object() {
            metadata = json!({});
        }
        metadata["itemIdentityVersion"] = json!(2);
        let changes = json!({
            "nativeThreadRef": {"driver": self.adapter.driver, "nativeId": native, "strength": "strong"},
            "nativeConversationHeadRef": null,
            "nativeMetadata": metadata,
            "status": "idle",
            "updatedAt": self.adapter.host.env.now(),
        });
        Ok(ThreadSnapshot {
            provider_thread: amended(&self.adapter.driver, thread, changes),
            messages: Vec::new(),
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        })
    }

    /// `forkThread`: the agent copies the session as it is now.
    async fn fork(self: &Arc<Self>, input: &ForkThread) -> Result<ProviderThread, AdapterError> {
        let _transition = self.transitions.lock().await;
        let source = &input.source;
        self.lock().names.scoped = scoped(source);
        self.revive()
            .await
            .map_err(|error| self.protocol_of(error))?;
        let runtime = self
            .runtime()
            .ok_or_else(|| self.protocol_of(AcpError::Ended))?;
        if !runtime.session_can("fork") {
            return Err(self
                .adapter
                .protocol("ACP driver did not negotiate session/fork"));
        }
        let fork_meta = self.fork_meta(&runtime, input)?;
        let Some(native) = native_id(source) else {
            return Err(self.adapter.protocol(no_native(source)));
        };
        let meta = fork_meta.or_else(|| {
            let initialized = runtime.initialized();
            self.adapter.flavor.session_meta(&initialized)
        });
        let forked = runtime
            .fork(native, meta)
            .await
            .map_err(|error| self.protocol_of(error))?;
        {
            let mut state = self.lock();
            state.active = Some(forked.clone());
            state.belongs(&forked, &input.target_thread);
            state.configured = None;
            state.history.clear();
            state.names.scoped = true;
        }
        self.adapter.flavor.opened(&runtime);
        let thread = self.thread(&forked, &input.target_thread)?;
        let changes = json!({
            "ownerNodeId": input.owner_node,
            "forkedFrom": match &input.turn {
                Some(turn) => json!({"providerThreadId": source.id, "providerTurnId": turn}),
                None => json!({"providerThreadId": source.id}),
            },
        });
        let thread = amended(&self.adapter.driver, &thread, changes);
        self.lock().threads.insert(forked, thread.clone());
        Ok(thread)
    }

    async fn end(&self) {
        let running = self.lock().turn.as_ref().map(|turn| turn.id.clone());
        if let Some(turn) = running {
            self.close_transcripts(&turn).await;
        }
        self.update(|state, out, now| {
            // Under the lock: what is on its way to the agent sees it.
            self.ended.cancel();
            if let Some(turn) = &mut state.turn {
                turn.interrupted = true;
                state.finish(self, Ending::Interrupted, None, out, now);
            }
            state.end_released(out, now, "failed");
            state.forget_background(out, now);
        });
        let (runtime, idle) = {
            let mut state = self.lock();
            state.out = None;
            let idle = !std::mem::replace(&mut state.restart, true);
            (state.runtime.take(), idle)
        };
        if let Some(runtime) = runtime {
            if idle && !runtime.is_prompting() && runtime.session_can("close") {
                runtime.close_session().await;
            }
            runtime.kill();
            runtime.gone().await;
        }
        self.end_terminals(true).await;
    }
}

/// `itemIdentityVersion` of a thread.
fn scoped(thread: &ProviderThread) -> bool {
    let metadata = serde_json::to_value(&thread.native_metadata).unwrap_or_default();
    metadata["itemIdentityVersion"] == 2
}

fn no_native(thread: &ProviderThread) -> String {
    format!(
        "Provider thread {} does not have a native ACP session id",
        thread.id
    )
}

/// The session as the server holds it.
pub(super) struct AcpSession {
    shared: Arc<Shared>,
    opened: ProviderSession,
}

impl AcpSession {
    pub fn new(shared: Arc<Shared>, opened: ProviderSession) -> Self {
        Self { shared, opened }
    }
}

impl Drop for AcpSession {
    fn drop(&mut self) {
        self.shared.ended.cancel();
        if let Some(runtime) = self.shared.runtime() {
            runtime.kill();
        }
        if let Some(terminals) = self.shared.terminals.get() {
            terminals.end_now();
        }
    }
}

#[async_trait]
impl SessionRuntime for AcpSession {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.shared.adapter.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.shared.adapter.driver
    }

    fn provider_session(&self) -> &ProviderSession {
        &self.opened
    }

    fn shown_session(&self) -> ProviderSession {
        self.shared.lock().session.clone()
    }

    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            compact: self.shared.adapter.flavor.compacts(),
            await_background_tasks: self.shared.adapter.flavor.awaits_background_tasks(),
            holds_turn_for_background_wait: self.shared.adapter.flavor.awaits_background_tasks(),
            background_tasks_end_with_process: self
                .shared
                .adapter
                .flavor
                .background_tasks_end_with_process(),
            can_resume_after_restart: self
                .shared
                .runtime()
                .map(|runtime| runtime.reopen_method().is_some()),
            ..SessionFeatures::default()
        }
    }

    fn idle_timeout_ms(&self) -> Option<u64> {
        self.shared.adapter.flavor.idle_timeout_ms()
    }

    async fn await_background_tasks(
        &self,
        input: AwaitTasks,
    ) -> Result<Result<Vec<String>, UnmatchedTasks>, AdapterError> {
        Ok(Ok(self.shared.await_commands(&input)))
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let ensured = self.shared.ensure(&input).await;
        ensured.map_err(|cause| AdapterError::EnsureThread {
            driver: self.driver().clone(),
            thread: input.thread_id,
            cause: Some(Arc::new(cause)),
        })
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let thread = input.provider_thread.id.clone();
        self.shared
            .resume(input)
            .await
            .map_err(|cause| AdapterError::ResumeThread {
                driver: self.driver().clone(),
                session: self.opened.id.clone(),
                thread,
                cause: Some(Arc::new(cause)),
            })
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.shared.start(input).await
    }

    async fn compact_thread(&self, mut input: StartTurn) -> Result<(), AdapterError> {
        "/compact".clone_into(&mut input.message.text);
        self.shared.start(input).await
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        self.shared.steer(input, true).await
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.shared.interrupt(input).await
    }

    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.shared.respond(input)
    }

    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let read = self.shared.snapshot(thread).await;
        read.map_err(|cause| AdapterError::ReadThreadSnapshot {
            driver: self.driver().clone(),
            thread: thread.id.clone(),
            cause: Some(Arc::new(cause)),
        })
    }

    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        let rolled = self.shared.rollback(&input.provider_thread).await;
        rolled.map_err(|cause| AdapterError::RollbackThread {
            driver: self.driver().clone(),
            thread: input.provider_thread.id,
            checkpoint: Some(match input.target {
                talia_provider::RollbackTarget::ThreadStart { checkpoint }
                | talia_provider::RollbackTarget::Turn { checkpoint, .. } => checkpoint,
            }),
            cause: Some(Arc::new(cause)),
        })
    }

    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        let forked = self.shared.fork(&input).await;
        forked.map_err(|cause| AdapterError::ForkThread {
            driver: self.driver().clone(),
            thread: input.source.id,
            cause: Some(Arc::new(cause)),
        })
    }

    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        // Of one thread, upstream counts only the transcripts it is still
        // reading, and talia reads none.
        thread.is_none() && {
            let state = self.shared.lock();
            (self.shared.adapter.flavor.wakes_after_turn() || state.work.follows)
                && state.has_background_work()
        }
    }

    async fn close(&self) {
        self.shared.end().await;
    }
}
