//! The order of a start (`start` and `failStartingRun`,
//! `ProviderTurnStartService.ts:957-3640, 3805-3850`).

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use talia_contracts::{
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus, OrchestrationV2RunAttemptReason,
    OrchestrationV2RunAttemptStartedModes, OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2UserMessageInputIntent as Intent, ThreadTokenUsageSnapshot,
};
use talia_kernel::{
    Admission, BaselineInput, Cause, ContextHandoffs, EffectError, Env, EventSink, FolderLease,
    PolicyAboveCeiling, ReadError, Reads, RecordFilter, RootRun, RunControls, SessionError,
    SinkError, StartingRun, TurnStartContext, TurnStarter, Write, cause,
};
use talia_model::*;
use talia_provider::*;
use tokio_util::sync::CancellationToken;

use crate::Services;
use crate::controls::{Controls, Current};
use crate::delivery::{DeliverySession, Inline, Prompt};
use crate::failure::{self, Class};
use crate::fork::{self, Forked, SideChat};
use crate::handoff::Recovery;
use crate::load::Loaded;
use crate::rewound::Rewound;
use crate::settle::{Ending, Outcome, Starting, settle};
use crate::{checks, notes, prompt, records};

/// Shown when nothing better is known (`START_GAVE_UP_MESSAGE`).
const GAVE_UP: &str = "T3 Code could not start this turn. Send the message again; if it keeps failing, check the server logs.";
/// The web app offers to recreate the folder for this code.
pub(crate) const WORKSPACE_MISSING: &str = "t3_workspace_missing";

/// Why a start goes no further.
pub(crate) enum Halt {
    /// Nothing is left to do: the run ended here, or it was stopped meanwhile.
    Settled,
    /// Earlier turns were settled as dropped, which changes what a start reads.
    Again,
    /// The worktree was made again and its setup has to run, without the lease.
    /// It can take long, so everything is read again after it.
    NeedsSetUp(Arc<Start>),
    /// A delegated task lost its launch slot and waits for another, without the
    /// lease too.
    NotAdmitted,
    /// The thread got another folder while this waited for the one it had.
    Moved,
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
    #[error("Native fork transfer {0} has no source provider execution.")]
    ForkSource(ContextTransferId),
}

/// [`TurnStarter`] over the services around it.
pub struct Starter {
    pub(crate) services: Services,
    /// Of the one start of a delegated task this was made for.
    pub(crate) admission: Option<Arc<dyn Admission>>,
}

/// One start: the run, what was read about it and whom to call.
pub(crate) struct Start {
    pub services: Services,
    pub admission: Option<Arc<dyn Admission>>,
    pub context: TurnStartContext,
    pub starting: Starting,
    pub provider_thread: ProviderThread,
    pub session_id: ProviderSessionId,
    pub scope: CheckpointScope,
    pub message: Message,
    pub will_retry: bool,
    /// The messages that a provider runs as commands; they take no context.
    pub commands: HashSet<MessageId>,
    /// History that earlier starts prepared and no agent took.
    pub carried: Vec<ContextHandoff>,
    pub rewound: Rewound,
    /// The native conversation of another thread that this run is to copy.
    pub fork: Option<ContextTransfer>,
    pub side_chat: SideChat,
    pub recovery: tokio::sync::OnceCell<Option<Recovery>>,
    /// The session of this start, once it is open.
    session: std::sync::OnceLock<Arc<dyn SessionRuntime>>,
    /// The message this start sends, when its agent is told where to read it.
    pub reference: std::sync::OnceLock<(MessageId, String)>,
}

/// What [`Start::hand_over`] needs beyond the start itself.
struct Ready {
    session: Arc<dyn SessionRuntime>,
    policy: RuntimePolicy,
    prompt: Prompt,
    baseline: Option<BoxFuture<'static, ()>>,
    loaded: Loaded,
    resume: bool,
}

impl Starter {
    pub fn new(services: Services) -> Self {
        Self {
            services,
            admission: None,
        }
    }

    async fn run(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        will_retry: bool,
        captured: &Captured,
    ) -> Result<(), Halt> {
        // Before the wait for the folder, which can fail too.
        captured.note(
            thread_id,
            self.stored_run(thread_id, run_id).await?.as_ref(),
        );
        let leased = self.lease(thread_id).await?;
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
        captured.note(thread_id, Some(run));
        let (lease, folder) = leased.unzip();
        let lease = lease.map(Arc::new);
        if folder.is_some_and(|folder| folder != folder_of(&context.records.thread)) {
            return Err(Halt::Moved);
        }
        let mut start = Start::new(self.services.clone(), context, run_id, will_retry)
            .ok_or_else(|| StartError::Incomplete(run_id.clone()))?;
        start.admission.clone_from(&self.admission);
        let start = Arc::new(start);
        let ready = start.prepare(lease.as_ref()).await?;
        // From the write on the run must have an owner, also when the caller
        // stops waiting. The executor hears of that: a run that was stopped
        // must not reach the agent any more.
        let gone = CancellationToken::new();
        let _waits = gone.clone().drop_guard();
        match tokio::spawn(start.hand_over(ready, gone, lease)).await {
            Ok(result) => result,
            Err(error) => Err(Halt::Failed(cause(error))),
        }
    }

    async fn stored_run(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<Option<Run>, ReadError> {
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.services.reads.get();
        let records = reads.thread_records(thread_id, &[RecordField::Runs], filter);
        let mut runs = records.await?.runs.into_iter();
        Ok(runs.find(|run| run.id == *run_id))
    }

    /// Waits until nobody changes the thread's folder, and keeps it so until the
    /// run is shown as running. What the start reads, it reads after this.
    async fn lease(&self, thread_id: &ThreadId) -> Result<Option<(FolderLease, Folder)>, Halt> {
        let Some(leases) = self.services.leases.get() else {
            return Ok(None);
        };
        let thread = self.services.reads.get().find_thread(thread_id).await?;
        let Some(thread) = thread.filter(|thread| thread.deleted_at.is_none()) else {
            return Ok(None);
        };
        let worktree = thread.worktree_path.as_ref().map(|path| path.as_str());
        let lease = leases.start_turn(&thread.project_id, worktree);
        let lease = lease.await.map_err(Halt::Failed)?;
        Ok(Some((lease, folder_of(&thread))))
    }
}

/// The attempt that a start is for, which is the one to end when the last try
/// fails. Another can be current by then.
#[derive(Default)]
struct Captured(Mutex<Option<StartingRun>>);

impl Captured {
    fn note(&self, thread_id: &ThreadId, run: Option<&Run>) {
        let Some(run) = run.filter(|run| run.status == RunStatus::Starting) else {
            return;
        };
        if let (Some(attempt), Some(node)) = (&run.active_attempt_id, &run.root_node_id) {
            let starting = StartingRun {
                thread_id: thread_id.clone(),
                run_id: run.id.clone(),
                attempt_id: attempt.clone(),
                root_node_id: node.clone(),
                message: None,
            };
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(starting);
        }
    }
}

/// What says where a thread works: its worktree, or its project's folder.
type Folder = (ProjectId, Option<String>);

fn folder_of(thread: &Thread) -> Folder {
    let worktree = thread.worktree_path.as_ref();
    (thread.project_id.clone(), worktree.map(ToString::to_string))
}

#[async_trait]
impl TurnStarter for Starter {
    async fn start(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        will_retry: bool,
    ) -> Result<(), EffectError> {
        let captured = Captured::default();
        // Upstream starts again at most twice, and as often after each setup.
        let mut again = 0;
        let started = loop {
            match self.run(thread_id, run_id, will_retry, &captured).await {
                Err(Halt::NeedsSetUp(start)) => match start.set_up_worktree().await {
                    Ok(()) => again = 0,
                    ended => break ended,
                },
                Err(Halt::NotAdmitted) => match self.wait_again().await {
                    Ok(()) => again = 0,
                    ended => break ended,
                },
                Err(Halt::Moved) => {}
                Err(Halt::Again) if again < 2 => again += 1,
                started => break started,
            }
        };
        let error = match started {
            Ok(())
            | Err(
                Halt::Settled | Halt::Again | Halt::NeedsSetUp(_) | Halt::NotAdmitted | Halt::Moved,
            ) => {
                return Ok(());
            }
            Err(Halt::Failed(error)) => error,
        };
        let captured = captured.0.into_inner();
        match captured.unwrap_or_else(PoisonError::into_inner) {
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
            outcome: Outcome::Failed(failure::failure(Class::Unknown, message, None)),
            item_provider_thread: run.provider_thread_id.clone(),
            instance: None,
            started: false,
            provider_thread: None,
        };
        let services = &self.services;
        let (env, sink) = (services.env.get(), services.sink.get());
        match settle(env, &**sink, &state, &records.turn_items, ending).await {
            Ok(())
            | Err(
                Halt::Settled | Halt::Again | Halt::NeedsSetUp(_) | Halt::NotAdmitted | Halt::Moved,
            ) => Ok(()),
            Err(Halt::Failed(error)) => Err(failed(run_id, error, true)),
        }
    }
}

pub(crate) fn failed(run: &RunId, cause: Cause, retry: bool) -> EffectError {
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
        let commands = commands.map(|message| message.id.clone()).collect();
        let rewound = Rewound::of(records, run, &provider_thread, &commands);
        Some(Self {
            admission: None,
            fork: fork::pending_native_fork(records, run),
            side_chat: SideChat::of(records, run, &commands),
            carried: checks::pending_handoffs(records, run, &provider_thread, &commands, &rewound),
            rewound,
            recovery: tokio::sync::OnceCell::new(),
            session: std::sync::OnceLock::new(),
            reference: std::sync::OnceLock::new(),
            commands,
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
    pub fn handoffs(&self) -> Result<&Arc<dyn ContextHandoffs>, ReadError> {
        let handoffs = self.services.handoffs.get();
        handoffs.ok_or(ReadError::NotBuilt("the history of a fork"))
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

    pub fn context_usage(&self, loaded: &ProviderThread) -> Option<ThreadTokenUsageSnapshot> {
        self.known_usage(loaded).usage
    }

    /// Whether the open session puts messages into its agent's own history.
    pub fn injects_history(&self) -> bool {
        let session = self.session.get();
        session.is_some_and(|session| session.features().inject_history)
    }

    /// How full `loaded` is, with what its session knows of the chosen model.
    pub fn known_usage(&self, loaded: &ProviderThread) -> records::KnownUsage {
        let session = self.session.get().map(AsRef::as_ref);
        let stored = &self.provider_thread;
        records::known_usage(self.records(), self.run(), stored, loaded, session)
    }

    /// Everything before the run is shown as running.
    async fn prepare(self: &Arc<Self>, lease: Option<&Arc<FolderLease>>) -> Result<Ready, Halt> {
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

        self.retire_side_chat().await?;
        self.check_message(message).await?;
        self.restore_worktree(message, lease).await?;
        let policy = self.policy().await?;
        self.still_starting().await?;
        self.end_abandoned_turns().await?;
        self.still_admitted().await?;
        let baseline = self.baseline().await;
        let broken = self.provider_thread.status == ProviderThreadStatus::Error;
        // Opened without the broken native id, a session that was not live
        // starts fresh.
        let opens_fresh = broken
            && self.provider_thread.native_thread_ref.is_some()
            && self.sessions().get(&self.session_id).await.is_none();
        let session = self.open(&policy, manual).await?;
        let _ = self.session.set(Arc::clone(&session));
        self.still_starting().await?;
        self.check_compaction(message, &session).await?;
        let mut again = self.settle_dropped_turns(&session).await?;
        if !again {
            // Only the run of the message that waited may start on a copy.
            again = self.apply_compaction(message, &session, manual).await?;
        }
        if again {
            // The start that follows takes the same baseline; the two must not
            // write at once.
            if let Some(baseline) = baseline {
                baseline.await;
            }
            return Err(Halt::Again);
        }

        let resume = manual && unsent_message.is_none();
        let context = self
            .context_for_agent(message, unsent, resume, restarted)
            .await?;
        let words = self
            .words(message, unsent.unwrap_or(run), &session, manual)
            .await?;
        let prompt = Prompt {
            text: words.text,
            context,
            attachments: words.attachments,
            carried_steers: words.carried_steers,
            slash_command: prompt::is_slash_command(message),
            continues_with_note: notes::continues_with_note(self.records(), run),
        };
        let loaded = self
            .load_thread(&session, &policy, &prompt, opens_fresh)
            .await?;
        self.still_starting().await?;
        let carries = prompt.carries_context() || !loaded.earlier.is_empty();
        if resume && !session.features().resume_turn && !carries {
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
            resume,
        })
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
        let metadata = thread.native_metadata.as_ref();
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

    /// Shows the run as running and gives it to the executor. Failures of the
    /// executor are its own to record: a later attempt may be current by then.
    fn hand_over(
        self: Arc<Self>,
        ready: Ready,
        gone: CancellationToken,
        lease: Option<Arc<FolderLease>>,
    ) -> BoxFuture<'static, Result<(), Halt>> {
        async move {
            let Ready {
                session,
                policy,
                prompt,
                baseline,
                loaded,
                resume,
            } = ready;
            let Loaded {
                thread: loaded,
                moved,
                earlier,
                item,
                forked,
            } = loaded;
            let now = self.env().now();
            let running = self.running(&session, &loaded, now);
            let (run, attempt, root_node, mut thread) = running;
            if let Some(Forked::Told(handoff)) = &forked {
                thread.handoff_ids.push(handoff.clone());
                thread.forked_from = None;
            }
            let mut events =
                self.running_events(&session, &run, &attempt, &root_node, &thread, now);
            let mut at_run_start = item.as_ref().map(|_| self.recovered_item_place());
            if let Some(Forked::Copied(transfer)) = forked
                && let Some(native) = &thread.native_thread_ref
            {
                let consumed = self.consumed_fork(*transfer, native.clone(), now);
                let body = EventBody::ContextTransferUpdated(Box::new(consumed));
                let mut draft = self.draft(now, body).run(run.id.clone());
                draft.driver = Some(session.driver().clone());
                events.insert(2, draft);
            }
            if let Some(item) = item {
                let body = EventBody::TurnItemUpdated(Box::new(item));
                let draft = self.draft(now, body).run(run.id.clone());
                // After the records of the session, ahead of the run's.
                events.insert(2, draft);
            }
            for item in self.moved_item(now).await? {
                if let TurnItem::Handoff(item) = &item {
                    at_run_start = Some((run.id.clone(), item.id.clone()));
                }
                let body = EventBody::TurnItemUpdated(Box::new(item));
                events.push(self.draft(now, body).run(run.id.clone()));
            }
            let events = events.into_iter();
            let events = events.map(|draft| draft.with_id(self.env().event_id()));
            let written = self.sink().write(Write {
                events: events.collect(),
                turn_item_at_run_start: at_run_start,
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
            let inline = Arc::<Inline>::default();
            let carries = prompt.carries_context() || !earlier.is_empty();
            let deliver: Arc<dyn SessionRuntime> = if carries {
                Arc::new(DeliverySession::new(
                    Arc::clone(&self),
                    Arc::clone(&session),
                    prompt.clone(),
                    earlier,
                    Arc::clone(&inline),
                ))
            } else {
                Arc::clone(&session)
            };
            let message = &self.message;
            let message = TurnMessage {
                message_id: message.id.clone(),
                text: prompt.text.clone(),
                attachments: prompt.attachments.clone(),
                created_by: message.created_by.as_str().to_owned(),
                creation_source: message.creation_source.as_str().to_owned(),
                scheduled_task_id: message
                    .scheduled_task_id
                    .clone()
                    .flatten()
                    .map(|id| id.to_string()),
                sender_thread_id: message.sender_thread_id.clone().flatten(),
                carried_steers: prompt.carried_steers.clone(),
            };
            let controls = Controls {
                start: Arc::clone(&self),
                session,
                policy: policy.clone(),
                prompt,
                provider_thread: thread.clone(),
                attempt: attempt.clone(),
                inline,
                moved: AtomicBool::new(moved),
            };
            let run_id = run.id.clone();
            let command = format!("command:effect:provider-turn.start:{run_id}");
            // From here on others see that the thread works in the folder.
            drop(lease);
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
            // Asked for at least once, which is what gives the run its owner.
            let started = tokio::select! {
                biased;
                started = started => started,
                () = gone.cancelled() => return Ok(()),
            };
            if let Err(error) = started {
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
        thread.context_usage = self.context_usage(loaded).into();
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
        if let Some(handoff) = &self.rewound.handoff {
            run.context_handoff_id = Some(handoff.id.clone());
        }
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
    ) -> Vec<EventDraft> {
        let of_session = [
            EventBody::ProviderSessionUpdated(Box::new(session.shown_session())),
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
        of_session.into_iter().chain(of_run).collect()
    }
}
