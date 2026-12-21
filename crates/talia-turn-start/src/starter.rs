//! The order of a start (`start` and `failStartingRun`,
//! `ProviderTurnStartService.ts:957-3640, 3805-3850`).

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use talia_contracts::{
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2ExecutionNodeStatus as NodeStatus, OrchestrationV2ProviderThreadContextUsage,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus, OrchestrationV2RunAttemptReason,
    OrchestrationV2RunAttemptStartedModes, OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2TurnItemAssistantMessagePhase as Phase, OrchestrationV2TurnItemStatus,
    OrchestrationV2UserMessageInputIntent as Intent,
};
use talia_kernel::{
    BaselineInput, Cause, EffectError, Env, EventSink, PolicyAboveCeiling, ReadError, Reads,
    RecordFilter, RootRun, RunControls, SessionError, SinkError, StartingRun, TurnStartContext,
    TurnStarter, Write, cause,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::*;

use crate::Services;
use crate::controls::{Controls, Current};
use crate::delivery::{DeliverySession, Prompt};
use crate::failure::{self, Class};
use crate::settle::{Ending, Starting, at_rest, settle};
use crate::{notes, prompt, records};

/// Shown when nothing better is known (`START_GAVE_UP_MESSAGE`).
const GAVE_UP: &str = "T3 Code could not start this turn. Send the message again; if it keeps failing, check the server logs.";
/// The web app offers to recreate the folder for this code.
const WORKSPACE_MISSING: &str = "t3_workspace_missing";

/// Why a start goes no further.
#[derive(Debug)]
pub(crate) enum Halt {
    /// Nothing is left to do: the run ended here, or it was stopped meanwhile.
    Settled,
    Failed(Cause),
}

macro_rules! fails {
    ($($error:ty),*) => {
        $(impl From<$error> for Halt {
            fn from(error: $error) -> Self {
                Self::Failed(cause(error))
            }
        })*
    };
}
fails!(ReadError, SinkError, SessionError, AdapterError, StartError);

#[derive(Debug, thiserror::Error)]
pub(crate) enum StartError {
    #[error("Run {0} was not found.")]
    NotFound(RunId),
    #[error("Run {0} is missing its execution projection state.")]
    Incomplete(RunId),
}

/// [`TurnStarter`] over the services around it.
pub struct Starter {
    services: Services,
}

/// One start: the run, what was read about it and whom to call.
pub(crate) struct Start {
    services: Services,
    pub context: TurnStartContext,
    pub starting: Starting,
    pub provider_thread: ProviderThread,
    pub session_id: ProviderSessionId,
    pub scope: CheckpointScope,
    pub message: Message,
    pub will_retry: bool,
    /// The messages that a provider runs as commands; they take no context.
    commands: HashSet<MessageId>,
}

/// What [`Start::hand_over`] needs beyond the start itself.
struct Ready {
    session: Arc<dyn SessionRuntime>,
    policy: RuntimePolicy,
    prompt: Prompt,
    baseline: Option<BoxFuture<'static, ()>>,
    loaded: ProviderThread,
    moved: bool,
    resume: bool,
    attachments: Vec<ChatAttachment>,
}

impl Starter {
    pub fn new(services: Services) -> Self {
        Self { services }
    }

    async fn run(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        will_retry: bool,
        captured: &OnceLock<StartingRun>,
    ) -> Result<(), Halt> {
        let context = self
            .services
            .reads
            .get()
            .turn_start(thread_id, run_id)
            .await?;
        let run = context.records.runs.iter().find(|run| run.id == *run_id);
        let run = run.ok_or_else(|| StartError::NotFound(run_id.clone()))?;
        if context.records.thread.deleted_at.is_some() || run.status != RunStatus::Starting {
            return Ok(());
        }
        if let (Some(attempt), Some(node)) = (&run.active_attempt_id, &run.root_node_id) {
            let _ = captured.set(StartingRun {
                thread_id: thread_id.clone(),
                run_id: run_id.clone(),
                attempt_id: attempt.clone(),
                root_node_id: node.clone(),
                message: None,
            });
        }
        let start = Start::new(self.services.clone(), context, run_id, will_retry)
            .ok_or_else(|| StartError::Incomplete(run_id.clone()))?;
        let start = Arc::new(start);
        let ready = start.prepare().await?;
        // From the write on the run must have an owner, also when the caller
        // stops waiting.
        match tokio::spawn(start.hand_over(ready)).await {
            Ok(result) => result,
            Err(error) => Err(Halt::Failed(cause(error))),
        }
    }
}

#[async_trait]
impl TurnStarter for Starter {
    async fn start(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        will_retry: bool,
    ) -> Result<(), EffectError> {
        let captured = OnceLock::new();
        let started = self.run(thread_id, run_id, will_retry, &captured).await;
        let error = match started {
            Ok(()) | Err(Halt::Settled) => return Ok(()),
            Err(Halt::Failed(error)) => error,
        };
        match captured.into_inner() {
            Some(run) if !will_retry => {
                let run_id = run_id.as_str();
                tracing::warn!(run = run_id, %error, "the last attempt to start a run failed");
                self.fail_starting_run(run).await
            }
            // Without the attempt, whichever is current could be the wrong one.
            _ => Err(failed(run_id, error, true)),
        }
    }

    async fn fail_starting_run(&self, starting: StartingRun) -> Result<(), EffectError> {
        let run_id = &starting.run_id;
        let context = self
            .services
            .reads
            .get()
            .turn_start(&starting.thread_id, run_id);
        let context = context
            .await
            .map_err(|error| failed(run_id, cause(error), true))?;
        let records = context.records;
        let run = records.runs.iter().find(|run| run.id == *run_id);
        let Some(run) = run.filter(|run| {
            run.status == RunStatus::Starting
                && run.active_attempt_id.as_ref() == Some(&starting.attempt_id)
                && run.root_node_id.as_ref() == Some(&starting.root_node_id)
        }) else {
            return Ok(());
        };
        let Some(state) = Starting::of(&records, run) else {
            let error = cause(StartError::Incomplete(run_id.clone()));
            return Err(failed(run_id, error, false));
        };
        let message = starting.message.as_deref().unwrap_or(GAVE_UP);
        let ending = Ending {
            signal: "provider-turn-start-failure",
            title: "Turn failed to start",
            failure: failure::failure(Class::Unknown, message, None),
            item_provider_thread: run.provider_thread_id.clone(),
            instance: None,
            started: false,
            provider_thread: None,
        };
        let services = &self.services;
        let (env, sink) = (services.env.get(), services.sink.get());
        match settle(env, &**sink, &state, &records.turn_items, ending).await {
            Ok(()) | Err(Halt::Settled) => Ok(()),
            Err(Halt::Failed(error)) => Err(failed(run_id, error, true)),
        }
    }
}

fn failed(run: &RunId, cause: Cause, retry: bool) -> EffectError {
    EffectError {
        message: format!("Failed to start provider turn for run {run}."),
        retry,
        cause: Some(cause),
    }
}

impl Start {
    fn new(
        services: Services,
        context: TurnStartContext,
        run_id: &RunId,
        will_retry: bool,
    ) -> Option<Self> {
        let records = &context.records;
        let run = records.runs.iter().find(|run| run.id == *run_id)?;
        let starting = Starting::of(records, run)?;
        let mut threads = records.provider_threads.iter();
        let provider_thread = threads
            .find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())?
            .clone();
        let mut messages = records.messages.iter();
        let message = messages.find(|message| message.id == run.user_message_id)?;
        let mut scopes = records.checkpoint_scopes.iter();
        let scope = starting.root_node.checkpoint_scope_id.as_ref()?;
        let scope = scopes.find(|known| known.id == *scope)?.clone();
        let commands = records.messages.iter();
        let commands = commands.filter(|message| prompt::is_slash_command(message));
        Some(Self {
            commands: commands.map(|message| message.id.clone()).collect(),
            session_id: provider_thread.provider_session_id.clone()?,
            message: message.clone(),
            services,
            starting,
            provider_thread,
            scope,
            will_retry,
            context,
        })
    }

    pub fn env(&self) -> &Env {
        self.services.env.get()
    }
    pub fn reads(&self) -> &Arc<dyn Reads> {
        self.services.reads.get()
    }
    pub fn sink(&self) -> &Arc<dyn EventSink> {
        self.services.sink.get()
    }
    pub fn sessions(&self) -> &Arc<dyn talia_kernel::Sessions> {
        self.services.sessions.get()
    }
    pub fn records(&self) -> &ThreadRecords {
        &self.context.records
    }
    pub fn thread(&self) -> &Thread {
        &self.context.records.thread
    }
    pub fn run(&self) -> &Run {
        &self.starting.run
    }

    pub async fn read(
        &self,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let thread = &self.thread().id;
        self.reads().thread_records(thread, fields, filter).await
    }

    pub fn current(&self) -> Current {
        Current {
            reads: Arc::clone(self.reads()),
            thread_id: self.thread().id.clone(),
            run_id: self.run().id.clone(),
            attempt_id: self.starting.attempt.id.clone(),
        }
    }

    pub async fn still_starting(&self) -> Result<(), Halt> {
        if self.current().is(&[RunStatus::Starting]).await? {
            Ok(())
        } else {
            Err(Halt::Settled)
        }
    }

    pub fn draft(&self, now: Timestamp, body: EventBody) -> EventDraft {
        EventDraft::new(self.thread().id.clone(), now, body)
            .instance(self.run().provider_instance_id.clone())
    }

    /// Ends the run and halts.
    pub async fn settle(&self, ending: Ending<'_>) -> Halt {
        let items = &self.records().turn_items;
        let settled = settle(self.env(), &**self.sink(), &self.starting, items, ending);
        settled.await.err().unwrap_or(Halt::Settled)
    }

    /// Something upstream does and talia does not yet: better a plain error
    /// than a turn that lacks part of what the user sees.
    pub async fn refuse(&self, message: &str) -> Halt {
        let title = "Turn failed to start";
        let thread = &self.provider_thread;
        self.settle(Ending::message("not-supported", title, message, thread))
            .await
    }

    pub fn turn_start_error(
        &self,
        session: &Arc<dyn SessionRuntime>,
        cause: Cause,
    ) -> AdapterError {
        AdapterError::TurnStart {
            driver: session.driver().clone(),
            thread: self.thread().id.clone(),
            provider_thread: self.provider_thread.id.clone(),
            run: self.run().id.clone(),
            refused_before_prompt: false,
            cause: Some(cause),
        }
    }

    pub fn as_turn_start(
        &self,
        session: &Arc<dyn SessionRuntime>,
        error: AdapterError,
    ) -> AdapterError {
        match error {
            AdapterError::TurnStart { .. } => error,
            error => self.turn_start_error(session, cause(error)),
        }
    }

    pub fn context_usage(
        &self,
        loaded: &ProviderThread,
    ) -> Option<OrchestrationV2ProviderThreadContextUsage> {
        records::context_usage(self.records(), self.run(), &self.provider_thread, loaded)
    }

    /// Everything before the run is shown as running.
    async fn prepare(self: &Arc<Self>) -> Result<Ready, Halt> {
        let (run, attempt) = (self.run(), &self.starting.attempt);
        let restarted = attempt.reason == OrchestrationV2RunAttemptReason::SteeringRestart;
        let manual = run
            .manual_continuation_of_run_id
            .clone()
            .flatten()
            .is_some()
            && !restarted;
        let unsent = if manual {
            records::unsent_continuation_source(run, self.records())
        } else {
            None
        };
        let unsent_message = unsent.and_then(|source| {
            let mut messages = self.records().messages.iter();
            messages.find(|message| message.id == source.user_message_id)
        });
        let message = unsent_message.unwrap_or(&self.message);

        self.check_message(message).await?;
        self.check_supported(message).await?;
        let policy = self.policy().await?;
        self.still_starting().await?;
        self.end_abandoned_turns().await?;
        let baseline = self.baseline().await;
        let broken = self.provider_thread.status == ProviderThreadStatus::Error;
        // Opened without the broken native id, a session that was not live
        // starts fresh.
        let opens_fresh = broken
            && self.provider_thread.native_thread_ref.is_some()
            && self.sessions().get(&self.session_id).await.is_none();
        let session = self.open(&policy, manual).await?;
        self.still_starting().await?;

        let resume = manual && unsent_message.is_none();
        let context = self
            .context_for_agent(message, unsent, resume, restarted)
            .await?;
        let prompt = Prompt {
            text: self.user_text(message, &session),
            context,
            slash_command: prompt::is_slash_command(message),
            continues_with_note: notes::continues_with_note(self.records(), run),
        };
        let (loaded, moved) = self.load_thread(&session, &policy, opens_fresh).await?;
        self.still_starting().await?;
        if resume && !session.features().resume_turn && !prompt.carries_context() {
            let error = AdapterError::ResumeUnsupported {
                driver: session.driver().clone(),
                thread: self.provider_thread.id.clone(),
            };
            let title = "Native resume is unavailable";
            let ending = Ending::error("resume-unsupported", title, &error, &self.provider_thread);
            return Err(self.settle(ending).await);
        }
        Ok(Ready {
            session,
            policy,
            prompt,
            baseline,
            loaded,
            moved,
            resume,
            attachments: message.attachments.clone(),
        })
    }

    /// Messages that cannot be sent at all.
    async fn check_message(&self, message: &Message) -> Result<(), Halt> {
        if js::utf16_len(&message.text) > prompt::MAX_INPUT {
            let text = "Message exceeds 120,000 characters after expanding quotes. Shorten it and try again.";
            let mut ending = Ending::message(
                "expanded-input-too-long",
                "Message is too long",
                text,
                &self.provider_thread,
            );
            ending.failure = failure::failure(Class::ValidationError, text, None);
            return Err(self.settle(ending).await);
        }
        if message.attachments.is_empty()
            && prompt::is_compact_text(&message.text)
            && !self.context.has_conversation
        {
            let text = "Start a conversation before compacting this thread.";
            let native = self.last_native_thread();
            let title = "Cannot compact an empty thread";
            let mut ending = Ending::message("empty-compaction", title, text, native);
            ending.failure = failure::failure(Class::ValidationError, text, None);
            ending.instance = Some(native.provider_instance_id.clone());
            ending.started = true;
            ending.provider_thread = Some(at_rest(&self.provider_thread, self.env().now()));
            return Err(self.settle(ending).await);
        }
        Ok(())
    }

    /// The thread's last native session, which commands about it address.
    fn last_native_thread(&self) -> &ProviderThread {
        let native = |id: &ProviderThreadId| {
            let mut threads = self.records().provider_threads.iter();
            threads.find(|thread| {
                thread.id == *id
                    && thread.owner_node_id.is_none()
                    && thread.native_thread_ref.is_some()
            })
        };
        let earlier = self.records().runs.iter();
        let earlier = earlier.filter(|run| run.ordinal < self.run().ordinal);
        let used = earlier
            .filter_map(|run| Some((run.ordinal, native(run.provider_thread_id.as_ref()?)?)))
            .max_by_key(|(ordinal, _)| *ordinal);
        let active = self.thread().active_provider_thread_id.as_ref();
        used.map(|(_, thread)| thread)
            .or_else(|| native(active.unwrap_or(&self.provider_thread.id)))
            .unwrap_or(&self.provider_thread)
    }

    /// Turns that need a part of upstream that is not built.
    async fn check_supported(&self, message: &Message) -> Result<(), Halt> {
        let (records, run) = (self.records(), self.run());
        if prompt::has_references(&message.text) {
            let text = "This message quotes or attaches something that this server cannot pass to the agent yet. Send it as plain text.";
            return Err(self.refuse(text).await);
        }
        let fork = records.context_transfers.iter().any(|transfer| {
            transfer.r#type == TransferType::Fork
                && transfer.target_thread_id == self.thread().id
                && transfer.target_run_id.as_ref() == Some(&run.id)
                && transfer.status == TransferStatus::Pending
                && transfer.resolution.is_none()
        });
        if fork || self.has_pending_handoff() {
            let text = "This turn needs the earlier conversation handed over to the agent, which this server cannot do yet. Start a new thread to continue.";
            return Err(self.refuse(text).await);
        }
        // A command takes no history; the next message still owes it.
        if !prompt::is_slash_command(message) {
            let missed = records::missed_runs(records, run, &self.provider_thread.id);
            let missed: Vec<RunId> = missed.iter().map(|run| run.id.clone()).collect();
            if !missed.is_empty() && self.have_items(&missed).await? {
                let text = "An earlier message of this thread never reached the agent, and this server cannot send it along yet. Start a new thread to continue.";
                return Err(self.refuse(text).await);
            }
        }
        Ok(())
    }

    /// Whether history of this thread, or of the one it came from, still waits
    /// for this run (`isPendingForRun`, 1070-1136, without its exceptions for
    /// rewound runs: those are refused too).
    fn has_pending_handoff(&self) -> bool {
        use talia_contracts::{
            OrchestrationV2ContextHandoffDeliveryStatus as Delivery,
            OrchestrationV2ContextHandoffStatus as Status,
        };
        let (records, run) = (self.records(), self.run());
        let of_subagent = |handoff: &ContextHandoff| {
            let id = handoff.transfer_id.as_ref().and_then(Option::as_ref);
            records.context_transfers.iter().any(|transfer| {
                Some(&transfer.id) == id && transfer.r#type == TransferType::SubagentResult
            })
        };
        records.context_handoffs.iter().any(|handoff| {
            if handoff.status != Status::Ready || of_subagent(handoff) {
                return false;
            }
            if handoff.target_run_id == run.id {
                return true;
            }
            let mut runs = records.runs.iter();
            let Some(target) = runs.find(|run| run.id == handoff.target_run_id) else {
                return false;
            };
            let delivery = handoff.delivery.as_ref().and_then(Option::as_ref);
            let own = |id: &ProviderThreadId| {
                records
                    .provider_threads
                    .iter()
                    .any(|thread| thread.id == *id)
            };
            let settled = delivery.is_some_and(|delivery| delivery.status != Delivery::Pending)
                && !handoff.from_provider_thread_ids.is_empty()
                && handoff.from_provider_thread_ids.iter().all(own);
            handoff.to_provider_thread_id == self.provider_thread.id
                && match target.status {
                    RunStatus::Failed
                    | RunStatus::Interrupted
                    | RunStatus::Cancelled
                    | RunStatus::RolledBack => !settled,
                    RunStatus::Completed => {
                        delivery.is_none() && self.commands.contains(&target.user_message_id)
                    }
                    _ => false,
                }
        })
    }

    async fn have_items(&self, runs: &[RunId]) -> Result<bool, Halt> {
        let filter = RecordFilter {
            turn_item_run_ids: Some(runs.iter().cloned().map(Some).collect()),
            ..RecordFilter::default()
        };
        let stored = self.read(&[RecordField::TurnItems], filter).await?;
        Ok(stored.turn_items.iter().any(|item| match item {
            TurnItem::UserMessage(item) => item.run_id.as_ref().is_some_and(|id| runs.contains(id)),
            TurnItem::AssistantMessage(item) => {
                item.run_id.as_ref().is_some_and(|id| runs.contains(id))
            }
            _ => false,
        }))
    }

    async fn policy(&self) -> Result<RuntimePolicy, Halt> {
        let policies = self.services.policy.get();
        let selection = &self.run().model_selection;
        let error = match policies.resolve(self.thread(), selection, true).await {
            Ok(policy) => return Ok(policy),
            Err(error) => error,
        };
        if error.downcast_ref::<PolicyAboveCeiling>().is_none() {
            return Err(Halt::Failed(error));
        }
        let title = "Thread mode is above the policy limit";
        let text = error.to_string();
        let ending = Ending::message(
            "runtime-mode-above-ceiling",
            title,
            &text,
            &self.provider_thread,
        );
        Err(self.settle(ending).await)
    }

    /// A turn that the agent may still be working on although its run is over
    /// must stop before the session takes another.
    async fn end_abandoned_turns(&self) -> Result<(), Halt> {
        let thread = &self.provider_thread;
        let abandoned = records::abandoned_turns(self.records(), self.run(), &thread.id);
        let Some((last, _)) = abandoned.last() else {
            return Ok(());
        };
        if let Some(session) = self.sessions().get(&self.session_id).await {
            let stopped = session.interrupt_turn(InterruptTurn {
                provider_thread: thread.clone(),
                provider_turn_id: last.id.clone(),
                request_runtime_restart: true,
            });
            if let Err(error) = stopped.await {
                if self.will_retry {
                    return Err(error.into());
                }
                let title = "Provider turn recovery failed";
                let ending = Ending::error("provider-turn-recovery-failure", title, &error, thread);
                return Err(self.settle(ending).await);
            }
        }
        let now = self.env().now();
        let events = abandoned.into_iter().map(|(mut turn, run)| {
            let node = turn.node_id.clone();
            turn.status = TurnStatus::Interrupted;
            turn.completed_at = Some(now);
            let body = EventBody::ProviderTurnUpdated(Box::new(turn));
            EventDraft::new(self.thread().id.clone(), now, body)
                .run(run.id)
                .node(node)
                .instance(run.provider_instance_id)
                .with_id(self.env().event_id())
        });
        self.write_starting(events.collect()).await
    }

    /// Writes while the run still waits for this start, or halts.
    pub async fn write_starting(&self, events: Vec<Event>) -> Result<(), Halt> {
        let write = Write {
            events,
            guard: self.starting.guard(RunStatus::Starting),
            ..Write::default()
        };
        if self.sink().write(write).await?.committed {
            Ok(())
        } else {
            Err(Halt::Settled)
        }
    }

    /// The snapshot of the folder before the turn, taken while the agent
    /// starts. A restarted run may have edited the folder already, and a side
    /// chat shares its parent's, so neither takes one.
    async fn baseline(&self) -> Option<BoxFuture<'static, ()>> {
        let (thread, run) = (self.thread(), self.run());
        let source = self.baseline_source().await;
        if run.started_at.is_some() || thread.lineage.side_chat.flatten() == Some(true) {
            return Some(std::future::ready(()).boxed());
        }
        let runs = self.services.runs.get();
        Some(runs.fork_baseline(BaselineInput {
            scope: self.scope.clone(),
            ordinal_within_scope: run.ordinal.saturating_sub(1),
            source_ordinal_within_scope: source,
            project_id: thread.project_id.clone(),
            worktree_path: thread.worktree_path.as_ref().map(|path| path.to_string()),
        }))
    }

    /// The last run's checkpoint is still this run's baseline when every run
    /// since was a queued message steered into it (`findBaselineSourceOrdinal`).
    async fn baseline_source(&self) -> Option<u64> {
        let mut owners = Vec::new();
        let mut ordinal = self.run().ordinal.checked_sub(1)?;
        let earlier = self.records().runs.iter().rev();
        for previous in earlier.skip_while(|run| run.ordinal >= self.run().ordinal) {
            if previous.ordinal != ordinal {
                return None;
            }
            if previous.status == RunStatus::Cancelled && previous.checkpoint_id.is_none() {
                let item = derive::user_turn_item(&previous.user_message_id);
                let item = self.reads().turn_item(&self.thread().id, &item).await;
                if let Ok(Some(TurnItem::UserMessage(item))) = item
                    && item.input_intent == Intent::PromotedQueuedToSteer
                {
                    owners.push(item.run_id.clone());
                    ordinal = ordinal.checked_sub(1)?;
                    continue;
                }
            }
            let ended = matches!(
                previous.status,
                RunStatus::Completed | RunStatus::Interrupted | RunStatus::Cancelled
            );
            let steered = !owners.is_empty()
                && owners
                    .iter()
                    .all(|owner| owner.as_ref() == Some(&previous.id));
            let id = previous.checkpoint_id.as_ref()?;
            if !ended || !steered {
                return None;
            }
            let filter = RecordFilter {
                checkpoint_ids: Some(vec![id.clone()]),
                ..RecordFilter::default()
            };
            let stored = self.read(&[RecordField::Checkpoints], filter).await.ok()?;
            let ready = stored.checkpoints.iter().any(|checkpoint| {
                checkpoint.id == *id
                    && checkpoint.status.as_str() == "ready"
                    && checkpoint.run_id.as_ref() == Some(&previous.id)
                    && checkpoint.app_run_ordinal == Some(ordinal)
            });
            return ready.then_some(ordinal);
        }
        None
    }

    async fn open(
        &self,
        policy: &RuntimePolicy,
        manual: bool,
    ) -> Result<Arc<dyn SessionRuntime>, Halt> {
        let thread = &self.provider_thread;
        let run = self.run();
        let mut stored = self.records().provider_sessions.iter();
        let native = thread.native_thread_ref.as_ref();
        let native = native.filter(|_| thread.status != ProviderThreadStatus::Error);
        let metadata = thread.native_metadata.as_ref().and_then(Option::as_ref);
        let opened = self.sessions().open(OpenSession {
            thread_id: self.thread().id.clone(),
            provider_session_id: self.session_id.clone(),
            model_selection: run.model_selection.clone(),
            runtime_policy: policy.clone(),
            allow_prompt_suggestions: prompt::can_suggest(
                self.thread(),
                run,
                &self.message,
                manual,
            ),
            background_compaction: false,
            resume_from: stored
                .find(|session| session.id == self.session_id)
                .cloned(),
            initial_native_thread_id: native
                .and_then(|native| Some(native.native_id.as_ref()?.to_string())),
            item_identity_v2: metadata
                .is_some_and(|metadata| metadata.item_identity_version.flatten().is_some()),
        });
        let error = match opened.await {
            Ok(session) => return Ok(session),
            Err(error) => error,
        };
        let adapter = match &error {
            SessionError::Adapter(error) => Some(error),
            SessionError::Failed { cause, .. } => {
                cause.as_ref().and_then(|cause| cause.downcast_ref())
            }
            SessionError::WorkspaceMissing(_) => None,
        };
        let sign_in = matches!(
            adapter,
            Some(AdapterError::OpenSession {
                requires_sign_in: true,
                ..
            })
        );
        let missing = matches!(error, SessionError::WorkspaceMissing(_));
        if self.will_retry && !sign_in && !missing {
            return Err(error.into());
        }
        let signal = "provider-session-open-failure";
        let title = "Provider session failed to open";
        let ending = if missing {
            Ending::message(signal, title, &error.to_string(), thread).code(WORKSPACE_MISSING)
        } else {
            Ending::error(signal, title, &error, thread)
        };
        Err(self.settle(ending).await)
    }

    /// The words of the turn: who sent them, and what a program expects back.
    fn user_text(&self, message: &Message, session: &Arc<dyn SessionRuntime>) -> String {
        let text = prompt::with_sender_note(message, &message.text);
        let turns = &session.provider_session().capabilities.turns;
        let goals = matches!(session.driver().as_str(), "codex" | "claudeAgent")
            || turns.supports_native_goals.flatten() == Some(true);
        let schema = self.run().output_schema.as_ref().and_then(Option::as_ref);
        match schema {
            Some(schema)
                if !(goals && prompt::is_goal_command(message))
                    && !prompt::is_provider_command(message) =>
            {
                format!("{text}\n\n{}", prompt::output_instructions(schema))
            }
            _ => text,
        }
    }

    /// The notes that go ahead of the user's words (1912-2025).
    async fn context_for_agent(
        &self,
        message: &Message,
        unsent: Option<&Run>,
        resume: bool,
        restarted: bool,
    ) -> Result<String, Halt> {
        let (records, run) = (self.records(), self.run());
        let thread = &self.provider_thread.id;
        let scheduled = if resume || restarted {
            String::new()
        } else {
            self.scheduled_answer(message, unsent.unwrap_or(run))
                .await?
        };
        let mut parts = Vec::new();
        if !self.commands.contains(&run.user_message_id) {
            if notes::cut_by_server(records, run) {
                parts.push(notes::SERVER_FAILURE_INTERRUPT.to_owned());
            }
            let cancelled = notes::pending_cancelled_work(records, run, thread, &self.commands);
            if !cancelled.is_empty() {
                parts.push(notes::restart_cancelled(&cancelled));
            }
            parts.extend(self.stopped_tasks().await?);
            let watches = notes::pending_stopped_watches(records, thread, &self.commands);
            if !watches.is_empty() {
                parts.push(notes::stopped_watches(&watches));
            }
        }
        parts.push(scheduled);
        parts.retain(|part| !part.is_empty());
        Ok(parts.join("\n\n"))
    }

    /// Delegated tasks that a Stop ended. A read that fails fails the start: a
    /// turn without the note would count as having told the agent.
    async fn stopped_tasks(&self) -> Result<Option<String>, Halt> {
        let thread = &self.provider_thread.id;
        let stopped = notes::stopped_runs(&self.records().runs, thread);
        if stopped.is_empty() {
            return Ok(None);
        }
        let filter = RecordFilter {
            subagent_run_ids: Some(stopped),
            subagent_statuses: Some(vec!["interrupted"]),
            ..RecordFilter::default()
        };
        let tasks = self
            .read(&[RecordField::Subagents], filter)
            .await?
            .subagents;
        let mut pending =
            notes::pending_stopped_tasks(self.records(), thread, &tasks, &self.commands);
        // An omitted run may have told the agent already.
        if !pending.is_empty() && self.context.omitted_completed_runs {
            let fields = [
                RecordField::Runs,
                RecordField::Attempts,
                RecordField::ProviderTurns,
            ];
            let all = self.read(&fields, RecordFilter::default()).await?;
            pending = notes::pending_stopped_tasks(&all, thread, &tasks, &self.commands);
        }
        Ok((!pending.is_empty()).then(|| notes::stopped_tasks(&pending)))
    }

    /// The answer of a scheduled side session that the user may be replying to
    /// (1912-1976). The agent's own conversation does not have it.
    async fn scheduled_answer(&self, message: &Message, follow_up: &Run) -> Result<String, Halt> {
        let (records, run) = (self.records(), self.run());
        let fresh = |run: &Run| run.fresh_context.flatten() == Some(true);
        let delivered = records::delivered_attempts(&records.provider_turns);
        let reached = |run: &Run| {
            let mut attempts = records.attempts.iter();
            attempts.any(|attempt| attempt.run_id == run.id && delivered.contains(&attempt.id))
        };
        let own = &self.provider_thread.id;
        // Messages that never reached the agent do not separate the two.
        let mut first = follow_up;
        let mut earlier = records.runs.iter().rev();
        let mut earlier = earlier
            .by_ref()
            .filter(|run| run.ordinal < follow_up.ordinal);
        let mut previous = earlier.next();
        while let Some(run) = previous.filter(|run| {
            run.ordinal + 1 == first.ordinal
                && run.status == RunStatus::Failed
                && !fresh(run)
                && run.provider_thread_id.as_ref() == Some(own)
                && !reached(run)
        }) {
            first = run;
            previous = earlier.next();
        }
        let Some(previous) = previous.filter(|previous| {
            fresh(previous)
                && previous.ordinal + 1 == first.ordinal
                && previous.status == RunStatus::Completed
                && previous.provider_thread_id.as_ref() != Some(own)
                && previous
                    .completed_at
                    .is_some_and(|at| at <= first.requested_at)
        }) else {
            return Ok(String::new());
        };
        if fresh(run) || fresh(follow_up) || !may_reply(message) {
            return Ok(String::new());
        }
        let filter = RecordFilter {
            turn_item_run_ids: Some(vec![Some(previous.id.clone())]),
            turn_item_types: Some(vec!["user_message", "assistant_message"]),
            ..RecordFilter::default()
        };
        let items = self
            .read(&[RecordField::TurnItems], filter)
            .await?
            .turn_items;
        let original = if first.id == follow_up.id {
            Some(message.clone())
        } else {
            let filter = RecordFilter {
                message_ids: Some(vec![first.user_message_id.clone()]),
                ..RecordFilter::default()
            };
            let stored = self.read(&[RecordField::Messages], filter).await?.messages;
            let mut stored = stored.into_iter();
            stored.find(|message| message.id == first.user_message_id)
        };
        if !original.is_some_and(|original| may_reply(&original))
            || !records::is_scheduled_fresh_run(previous, &items)
        {
            return Ok(String::new());
        }
        let answer = items.iter().rev().find_map(|item| match item {
            TurnItem::AssistantMessage(item)
                if item.provider_thread_id == previous.provider_thread_id
                    && item.run_id.as_ref() == Some(&previous.id) =>
            {
                Some(item)
            }
            _ => None,
        });
        let answer = answer.filter(|answer| {
            let phase = answer.phase.as_ref().and_then(Option::as_ref);
            answer.status == OrchestrationV2TurnItemStatus::Completed
                && !answer.streaming
                && !matches!(phase, Some(Phase::Commentary | Phase::PartialAnswer))
        });
        Ok(answer.map_or_else(String::new, |answer| {
            prompt::scheduled_response(&answer.text)
        }))
    }

    /// Shows the run as running and gives it to the executor. Failures of the
    /// executor are its own to record: a later attempt may be current by then.
    fn hand_over(self: Arc<Self>, ready: Ready) -> BoxFuture<'static, Result<(), Halt>> {
        async move {
            let Ready {
                session,
                policy,
                prompt,
                baseline,
                loaded,
                moved,
                resume,
                attachments,
            } = ready;
            let now = self.env().now();
            let running = self.running(&session, &loaded, now);
            let (run, attempt, root_node, thread) = running;
            let written = self.sink().write(Write {
                events: self.running_events(&session, &run, &attempt, &root_node, &thread, now),
                guard: self.starting.guard(RunStatus::Starting),
                ..Write::default()
            });
            if !written.await?.committed {
                return Ok(());
            }
            let sessions = self.sessions();
            let hold = sessions.hold_for_turn(&self.session_id, &thread.id, run.ordinal);
            let hold = hold.await;
            let baseline = baseline.map(|baseline| {
                async move {
                    baseline.await;
                    drop(hold);
                }
                .boxed()
            });
            let subagents = &self.context.routable_subagents;
            let threads = subagents.iter().filter_map(|to| to.child_thread_id.clone());
            let provider_threads = subagents
                .iter()
                .filter_map(|to| to.provider_thread_id.clone());
            let records = self.records();
            let provider_turn_ordinal =
                records::next_provider_turn_ordinal(records, &thread.id, &attempt.id);
            let has_turns =
                records::native_thread_has_turns(records, &self.provider_thread, &loaded);
            let deliver: Arc<dyn SessionRuntime> = if prompt.carries_context() {
                Arc::new(DeliverySession::new(
                    Arc::clone(&session),
                    prompt.clone(),
                    self.current(),
                ))
            } else {
                Arc::clone(&session)
            };
            let message = &self.message;
            let message = TurnMessage {
                message_id: message.id.clone(),
                text: prompt.text.clone(),
                attachments,
                created_by: message.created_by.as_str().to_owned(),
                creation_source: message.creation_source.as_str().to_owned(),
                scheduled_task_id: message
                    .scheduled_task_id
                    .clone()
                    .flatten()
                    .map(|id| id.to_string()),
                sender_thread_id: message.sender_thread_id.clone().flatten(),
                carried_steers: Vec::new(),
            };
            let controls = Controls {
                start: Arc::clone(&self),
                session,
                policy: policy.clone(),
                prompt,
                provider_thread: thread.clone(),
                attempt: attempt.clone(),
                moved: AtomicBool::new(moved),
            };
            let run_id = run.id.clone();
            let command = format!("command:effect:provider-turn.start:{run_id}");
            let started = self.services.runs.get().start_root_run(RootRun {
                command_id: CommandId::new(command).map_err(|error| Halt::Failed(cause(error)))?,
                app_thread: self.thread().clone(),
                provider_session_id: self.session_id.clone(),
                session: deliver,
                model_selection: run.model_selection.clone(),
                run,
                root_node,
                checkpoint_scope: self.scope.clone(),
                provider_thread: thread,
                attempt,
                baseline,
                provider_turn_ordinal,
                native_thread_has_turns: Some(has_turns),
                resume,
                related_thread_ids: threads.collect(),
                related_provider_thread_ids: provider_threads.collect(),
                message,
                inline_context_length: None,
                runtime_policy: policy,
                controls: Arc::new(controls) as Arc<dyn RunControls>,
            });
            if let Err(error) = started.await {
                tracing::warn!(run = run_id.as_str(), %error, "the run failed after it started");
            }
            Ok(())
        }
        .boxed()
    }

    fn running(
        &self,
        session: &Arc<dyn SessionRuntime>,
        loaded: &ProviderThread,
        now: Timestamp,
    ) -> (Run, RunAttempt, Node, ProviderThread) {
        let stored = &self.provider_thread;
        let mut run = self.run().clone();
        let mut thread = loaded.clone();
        thread.context_usage = Some(self.context_usage(loaded));
        thread.id = stored.id.clone();
        thread.driver = session.driver().clone();
        thread.provider_instance_id = run.provider_instance_id.clone();
        thread.provider_session_id = Some(self.session_id.clone());
        thread.app_thread_id = Some(self.thread().id.clone());
        thread.owner_node_id = stored.owner_node_id.clone();
        thread.first_run_ordinal = stored.first_run_ordinal.or(Some(run.ordinal));
        thread.last_run_ordinal = Some(run.ordinal);
        thread.handoff_ids = stored.handoff_ids.clone();
        thread.forked_from = stored.forked_from.clone();
        thread.status = ProviderThreadStatus::Active;
        thread.created_at = stored.created_at;
        thread.updated_at = now;
        run.status = RunStatus::Running;
        run.started_at = run.started_at.or(Some(now));
        let mut attempt = self.starting.attempt.clone();
        if let Some(native) = records::native_id(&thread) {
            attempt.native_thread_id = Some(Some(native.to_owned()));
        }
        attempt.status = AttemptStatus::Running;
        attempt.started_at = Some(now);
        attempt.started_modes = Some(Some(OrchestrationV2RunAttemptStartedModes {
            runtime_mode: self.thread().runtime_mode,
            interaction_mode: self.thread().interaction_mode,
        }));
        let mut root_node = self.starting.root_node.clone();
        root_node.status = NodeStatus::Running;
        root_node.started_at = Some(now);
        (run, attempt, root_node, thread)
    }

    fn running_events(
        &self,
        session: &Arc<dyn SessionRuntime>,
        run: &Run,
        attempt: &RunAttempt,
        root_node: &Node,
        thread: &ProviderThread,
        now: Timestamp,
    ) -> Vec<Event> {
        let of_session = [
            EventBody::ProviderSessionUpdated(Box::new(session.provider_session().clone())),
            EventBody::ProviderThreadUpdated(Box::new(thread.clone())),
        ];
        let of_session = of_session.map(|body| {
            let mut draft = self.draft(now, body);
            draft.driver = Some(session.driver().clone());
            draft
        });
        let of_run = [
            EventBody::RunUpdated(Box::new(run.clone())),
            EventBody::RunAttemptUpdated(Box::new(attempt.clone())),
            EventBody::NodeUpdated(Box::new(root_node.clone())),
        ];
        let of_run = of_run.map(|body| {
            let draft = self.draft(now, body).run(run.id.clone());
            draft.node(root_node.id.clone())
        });
        let drafts = of_session.into_iter().chain(of_run);
        drafts
            .map(|draft| draft.with_id(self.env().event_id()))
            .collect()
    }
}

/// Whether the message can be an answer to what a schedule said.
fn may_reply(message: &Message) -> bool {
    let context = message.context.as_ref().and_then(Option::as_ref);
    // A quoted answer already says what the message is about.
    let quotes = context.is_some_and(|context| {
        let json = serde_json::to_value(context).unwrap_or_default();
        let records = json["records"].as_array();
        records.is_some_and(|records| records.iter().any(|record| record["kind"] == "response"))
    });
    message.created_by == talia_contracts::OrchestrationV2Actor::User
        && message.scheduled_task_id.clone().flatten().is_none()
        && message.notification.clone().flatten().is_none()
        && !quotes
        && !prompt::is_slash_command(message)
}
