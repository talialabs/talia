//! One command from its locks to its commit (`dispatchWithReceipt` and
//! `dispatchCommandWithReceipt`, `Orchestrator.ts:19306-19872`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    // `Variant3` is the state `failed`.
    OrchestrationV2ThreadHandoff as ThreadHandoff,
};
use talia_kernel::{
    CommandCommit, CommandReceipt, CommandTable, Committed, Decide, DelegationHooks, DispatchError,
    DispatchOptions, Dispatched, Dispatcher, Env, EventSink, LegacyTranscripts, ManagedCeiling,
    Overlay, Plan, QueueControl, Reads, ReceiptStatus, RejectedCommand, SinkError, StartNext,
    StopListener, ThreadGuard, cause,
};
use talia_model::*;
use talia_prims::meter;

use crate::locks::{Held, Locks, find};
use crate::policy::{self, set};
use crate::tasks::Tasks;
use crate::{contained, text};

tokio::task_local! {
    /// Set while this task holds a command's locks.
    static DISPATCHING: ();
}

pub struct Services {
    pub env: Need<Env>,
    pub sink: Need<dyn EventSink>,
    pub reads: Need<dyn Reads>,
    pub overlay: Need<dyn Overlay>,
    pub commands: Need<CommandTable>,
    pub queue: Want<dyn QueueControl>,
    pub delegation: Want<dyn DelegationHooks>,
    pub ceiling: Want<dyn ManagedCeiling>,
    pub transcripts: Want<dyn LegacyTranscripts>,
    /// Told of every `thread.stop` that was accepted.
    pub stops: Want<dyn StopListener>,
    pub tasks: Arc<Tasks>,
}

/// The [`Dispatcher`].
pub struct Engine(Arc<Inner>);

struct Inner {
    services: Services,
    locks: Locks,
}

impl Engine {
    pub fn new(services: Services) -> Self {
        let locks = Locks::default();
        Self(Arc::new(Inner { services, locks }))
    }

    /// Gives a command that a client just sent its place among the messages and
    /// Stops of its thread, before anything else is done for it.
    pub async fn arrive(&self, command: &Command) -> Option<Arrival> {
        if !policy::keeps_its_place(command) {
            return None;
        }
        let clock = self.0.services.env.get().clock.as_ref();
        self.0.locks.arrive(command, clock).await;
        Some(Arrival {
            inner: Arc::clone(&self.0),
            thread_id: command.thread_id().clone(),
            command_id: command.command_id().clone(),
        })
    }
}

/// Dropped when the call ends: a command that was never dispatched leaves its place.
#[must_use]
pub struct Arrival {
    inner: Arc<Inner>,
    thread_id: ThreadId,
    command_id: CommandId,
}

impl Drop for Arrival {
    fn drop(&mut self) {
        drop(self.inner.locks.place(&self.thread_id, &self.command_id));
    }
}

#[async_trait]
impl Dispatcher for Engine {
    async fn dispatch(
        &self,
        command: Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        if DISPATCHING.try_with(|()| ()).is_ok() {
            // It would wait for a lock its own caller holds, for ever.
            let why = "dispatch was called while deciding another command";
            tracing::error!(command = command.kind(), "{why}");
            return Err(DispatchError::failed(&command, cause(why)));
        }
        let inner = Arc::clone(&self.0);
        let mut place = { &inner.locks }.place(command.thread_id(), command.command_id());
        inner.ensure_transcripts(&command).await?;
        // On the caller's task, so that a caller's commands keep their order.
        // Until the locks are there, dropping the call drops the command.
        let reads = inner.services.reads.get();
        if let Some(handler) = inner.services.commands.get().get(command.kind()) {
            let ready = handler.before_locks(reads.as_ref(), &command, &mut place);
            ready.await?;
        }
        let held = inner.locks.acquire(&command, reads.as_ref(), place).await?;
        // From here the command runs to its end, also when the client that sent
        // it is gone: a commit is always followed by its publishing and by what
        // the queue does next. A task also starts with an empty stack.
        let command = Arc::new(command);
        let run = {
            let (inner, command) = (Arc::clone(&inner), Arc::clone(&command));
            DISPATCHING.scope((), async move {
                let result = inner.run(Under::of(&held), &command, options).await;
                drop(held);
                result
            })
        };
        match self.0.services.tasks.spawn(run).await {
            Ok(result) => result,
            Err(error) => {
                tracing::error!(command = command.kind(), %error, "a dispatch did not finish");
                Err(broke(&command))
            }
        }
    }

    async fn dispatch_held(
        &self,
        lock: &ThreadGuard,
        command: Command,
    ) -> Result<Dispatched, DispatchError> {
        let options = DispatchOptions::default();
        self.dispatch_held_with(lock, command, options).await
    }

    async fn dispatch_held_with(
        &self,
        lock: &ThreadGuard,
        command: Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        if lock.thread_id() != command.thread_id() {
            let why = format!("the lock of thread {} is held", lock.thread_id());
            return Err(DispatchError::failed(&command, cause(why)));
        }
        self.0.ensure_transcripts(&command).await?;
        let held = Under {
            thread: lock,
            cascade: &[],
        };
        let run = self.0.run(held, &command, options);
        DISPATCHING.scope((), run).await
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.0.locks.threads.thread(thread_id.clone()).await
    }
}

/// The locks a command runs under, its own or its caller's.
#[derive(Clone, Copy)]
struct Under<'a> {
    thread: &'a ThreadGuard,
    /// The threads a cascade takes along.
    cascade: &'a [ThreadId],
}

impl<'a> Under<'a> {
    fn of(held: &'a Held) -> Self {
        Self {
            thread: &held.thread,
            cascade: &held.cascade,
        }
    }
}

/// Nothing about it is stored: a defect upstream does not record either.
fn broke(command: &Command) -> DispatchError {
    let why = "The server hit an unexpected error while handling this command.";
    DispatchError::failed(command, cause(why))
}

fn failed(command: &Command) -> impl Fn(SinkError) -> DispatchError + '_ {
    |error| DispatchError::failed(command, cause(error))
}

/// `mapDispatchError` around what the queue and the delegated tasks do.
fn follow(command: &Command) -> impl Fn(DispatchError) -> DispatchError + '_ {
    |error| DispatchError::failed(command, cause(error))
}

impl Inner {
    fn sink(&self) -> &Arc<dyn EventSink> {
        self.services.sink.get()
    }

    /// `ensureCommandTranscripts`: nothing is added to a thread of the old
    /// format before what was said in it is there.
    async fn ensure_transcripts(&self, command: &Command) -> Result<(), DispatchError> {
        let Some(transcripts) = self.services.transcripts.get() else {
            return Ok(());
        };
        for thread_id in policy::spoken_in(command) {
            let ensured = transcripts.ensure_transcript(thread_id).await;
            ensured.map_err(|error| DispatchError::failed(command, error))?;
        }
        Ok(())
    }

    /// `withCommandMetrics`: each command counted by how it ends and timed,
    /// without the wait for its locks.
    async fn run(
        &self,
        held: Under<'_>,
        command: &Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let labels = vec![("commandType", command.kind().to_owned())];
        let run = self.decide_and_commit(held, command, options);
        let counter = &meter::COMMANDS;
        let timer = Some(&meter::COMMAND_DURATION);
        meter::measured(counter, timer, labels, run).await
    }

    async fn decide_and_commit(
        &self,
        held: Under<'_>,
        command: &Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let receipt = self.sink().receipt(command.command_id()).await;
        if let Some(receipt) = receipt.map_err(failed(command))? {
            return self.replay(held, command, receipt).await;
        }
        let options = self.under_ceiling(options);
        self.check_modes(command, &options).await?;
        if let Some(why) = options.called_off {
            let error = DispatchError::failed(command, cause(why));
            return Err(self.refuse(command, error).await);
        }
        if policy::starts_the_queue_first(command) {
            let after = StartNext {
                latest_run_ended: true,
                ..StartNext::default()
            };
            self.start_queue_with_steers(held, after)
                .await
                .map_err(follow(command))?;
        }
        let mut plan = match self.decide(held, command, &options).await {
            Ok(plan) => plan,
            Err(Stopped::Refused(error)) => return Err(self.refuse(command, error).await),
            Err(Stopped::Panicked) => return Err(broke(command)),
        };
        if let Some(also) = options.also {
            let id = self.services.env.get().event_id();
            plan.events.push(also.with_id(id));
        }
        let committed = self.commit(command, plan).await?;
        self.check_receipt(command, &committed.receipt)?;
        // Before the thread's lock is let go, and for whoever sent it.
        if committed.committed
            && matches!(policy::client(command), Some(ClientCommand::ThreadStop(_)))
            && let Some(listener) = self.services.stops.get()
        {
            listener.stopped(command.thread_id());
        }
        self.after_commit(held, command, &committed).await?;
        Ok(Dispatched {
            sequence: committed.receipt.result_sequence,
            events: committed.events,
            replayed: !committed.committed,
        })
    }

    /// The caller's limit, lowered to the administrator's (`narrowToCeiling`).
    fn under_ceiling(&self, mut options: DispatchOptions) -> DispatchOptions {
        let ceiling = self.services.ceiling.get();
        if let Some((runtime, _)) = &mut options.mode_limit
            && let Some(ceiling) = ceiling.and_then(|ceiling| ceiling.runtime_mode())
        {
            *runtime = (*runtime).min(ceiling.max);
        }
        options
    }

    async fn check_modes(
        &self,
        command: &Command,
        options: &DispatchOptions,
    ) -> Result<(), DispatchError> {
        let Some(limit) = options.mode_limit else {
            return Ok(());
        };
        let reads = self.services.reads.get();
        let thread = find(reads.as_ref(), command.thread_id()).await?;
        // A deleted thread has no shell upstream; its decision refuses it.
        let Some(thread) = thread.filter(|thread| thread.deleted_at.is_none()) else {
            return Ok(());
        };
        match policy::exceeded_mode(limit, &thread) {
            None => Ok(()),
            Some(mode) => Err(DispatchError::AboveModeLimit {
                command_id: command.command_id().clone(),
                thread_id: thread.id.clone(),
                mode,
                runtime_mode: thread.runtime_mode,
                interaction_mode: thread.interaction_mode,
            }),
        }
    }

    async fn decide(
        &self,
        held: Under<'_>,
        command: &Command,
        options: &DispatchOptions,
    ) -> Result<Plan, Stopped> {
        let services = &self.services;
        let mut cx = Decide::new(
            held.thread,
            services.env.get(),
            services.reads.get(),
            services.overlay.get(),
            services.commands.get(),
        );
        cx.mode_limit = options.mode_limit;
        cx.can_remember_project_approval = options.can_remember_project_approval;
        cx.cascade = held.cascade.to_vec();
        // `nested` finds the handler, or refuses a command nobody has built.
        match contained(cx.nested(command)).await {
            Ok(decided) => decided.map_err(Stopped::Refused)?,
            Err(panic) => {
                tracing::error!(
                    command = command.kind(),
                    panic,
                    "a command handler panicked"
                );
                return Err(Stopped::Panicked);
            }
        }
        if cx.plan.events.is_empty() && !policy::may_change_nothing(command) {
            let why = cause("Command produced no domain events.");
            return Err(Stopped::Refused(DispatchError::failed(command, why)));
        }
        Ok(cx.plan)
    }

    /// Records a refusal, so the same command id gets the same answer again.
    async fn refuse(&self, command: &Command, error: DispatchError) -> DispatchError {
        let error = text::as_upstream(command, error);
        if !policy::is_recorded(command, &error) {
            return error;
        }
        let rejected = RejectedCommand {
            command_id: command.command_id().clone(),
            thread_id: command.thread_id().clone(),
            command_type: command.kind(),
            rejected_at: self.services.env.get().now(),
            error: text::user_facing(&error).unwrap_or_else(|| error.to_string()),
        };
        let receipt = match self.sink().commit_rejected(rejected).await {
            Ok(receipt) => receipt,
            Err(error) => return failed(command)(error),
        };
        match error {
            // The caller may now release the files it claimed. If the receipt is
            // an accepted one, another command with this id uses them.
            DispatchError::Dispatch {
                command_id,
                command_type,
                cause,
            } if policy::may_have_claimed_files(command)
                && receipt.status == ReceiptStatus::Rejected =>
            {
                DispatchError::Rejected {
                    command_id,
                    command_type,
                    cause,
                }
            }
            DispatchError::Rejected {
                command_id,
                command_type,
                cause,
            } if receipt.status == ReceiptStatus::Accepted => DispatchError::Dispatch {
                command_id,
                command_type,
                cause,
            },
            error => error,
        }
    }

    async fn commit(&self, command: &Command, plan: Plan) -> Result<Committed, DispatchError> {
        let last = plan.events.last().map(|event| event.occurred_at);
        let nothing = plan.events.is_empty() && plan.effects.is_empty();
        let commit = CommandCommit {
            command_id: command.command_id().clone(),
            thread_id: command.thread_id().clone(),
            command_type: command.kind(),
            accepted_at: last.unwrap_or_else(|| self.services.env.get().now()),
            events: plan.events,
            effects: plan.effects,
            // As upstream: a plan with nothing else in it cancels nothing.
            cancel_effects: plan.cancel_effects.filter(|_| !nothing),
            delegated_completion_only_run: plan.delegated_completion_only_run,
        };
        let committed = self.sink().commit_command(commit).await;
        committed.map_err(failed(command))
    }

    /// Whether the stored result of the command id is this command's.
    fn check_receipt(
        &self,
        command: &Command,
        receipt: &CommandReceipt,
    ) -> Result<(), DispatchError> {
        if receipt.status == ReceiptStatus::Rejected {
            let detail = receipt.error.clone();
            return Err(DispatchError::PreviouslyRejected {
                command_id: command.command_id().clone(),
                command_type: command.kind(),
                detail: detail.unwrap_or_else(|| "Previously rejected.".to_owned()),
            });
        }
        if receipt.thread_id != *command.thread_id() {
            return Err(DispatchError::CommandIdConflict {
                command_id: command.command_id().clone(),
                command_type: command.kind(),
                receipt_thread_id: receipt.thread_id.clone(),
                command_thread_id: command.thread_id().clone(),
            });
        }
        Ok(())
    }

    async fn replay(
        &self,
        held: Under<'_>,
        command: &Command,
        receipt: CommandReceipt,
    ) -> Result<Dispatched, DispatchError> {
        self.check_receipt(command, &receipt)?;
        // The receipt exists, so this stores nothing and reads the events.
        let earlier = self.commit(command, Plan::default()).await?;
        if let Some(options) = user_starts_queue(command) {
            self.start_queue(held, options)
                .await
                .map_err(follow(command))?;
        }
        Ok(Dispatched {
            sequence: receipt.result_sequence,
            events: earlier.events,
            replayed: true,
        })
    }

    async fn start_queue(&self, held: Under<'_>, options: StartNext) -> Result<(), DispatchError> {
        if let Some(queue) = self.services.queue.get() {
            queue.start_next_with(held.thread, options).await?;
        }
        Ok(())
    }

    async fn start_queue_with_steers(
        &self,
        held: Under<'_>,
        options: StartNext,
    ) -> Result<(), DispatchError> {
        if let Some(queue) = self.services.queue.get() {
            queue.requeue_all_unread_steers(held.thread).await?;
        }
        self.start_queue(held, options).await
    }

    /// What must follow a command before its thread is free again
    /// (`Orchestrator.ts:19668-19757`). The command stays committed when this
    /// fails.
    async fn after_commit(
        &self,
        held: Under<'_>,
        command: &Command,
        committed: &Committed,
    ) -> Result<(), DispatchError> {
        let latest_run_ended = || StartNext {
            latest_run_ended: true,
            ..StartNext::default()
        };
        if let Some(options) = user_starts_queue(command) {
            self.start_queue(held, options)
                .await
                .map_err(follow(command))?;
        }
        if frees_delivery(command, &committed.events)
            && let Some(delegation) = self.services.delegation.get()
        {
            let offered = delegation.offer_deliveries(held.thread).await;
            offered.map_err(follow(command))?;
        }
        if lets_queue_go_on(command) {
            self.start_queue(held, latest_run_ended())
                .await
                .map_err(follow(command))?;
        }
        // Wakes that waited for a push. A failure here must not make the caller
        // send the command again.
        let watch = matches!(
            policy::client(command),
            Some(
                ClientCommand::ThreadPullRequestWatch(_)
                    | ClientCommand::ThreadPullRequestUnlink(_)
            )
        ) || matches!(command, Command::Internal(internal)
            if matches!(internal.as_ref(), InternalCommand::ThreadPullRequestWatchSync { .. }));
        if watch {
            let started = self.start_queue_with_steers(held, latest_run_ended());
            if let Err(error) = started.await {
                let error = &error as &dyn std::error::Error;
                tracing::warn!(
                    thread = %command.thread_id(),
                    error,
                    "the queue did not start after a pull request watch changed"
                );
            }
        }
        Ok(())
    }
}

enum Stopped {
    Refused(DispatchError),
    Panicked,
}

fn user_starts_queue(command: &Command) -> Option<StartNext> {
    let queued_run_id = match policy::client(command)? {
        ClientCommand::QueueResume(_) => None,
        ClientCommand::QueuedRunStart(start) => Some(start.run_id.clone()),
        _ => return None,
    };
    Some(StartNext {
        user_started: true,
        queued_run_id,
        latest_run_ended: false,
    })
}

/// Whether the command can have freed the result of a delegated task for its
/// parent, the command's thread.
fn frees_delivery(command: &Command, events: &[Arc<StoredEvent>]) -> bool {
    let is_claimed = |event: &Arc<StoredEvent>| match &event.event.body {
        EventBody::SubagentUpdated(task) => {
            set(&task.completion_delivery).is_some_and(|d| d.state == DeliveryState::Claimed)
        }
        _ => false,
    };
    let is_delivery = |event: &Arc<StoredEvent>| match &event.event.body {
        EventBody::RunUpdated(run) => {
            set(&run.delegated_completion).is_some_and(|cohort| cohort.delivery.is_some())
        }
        _ => false,
    };
    match command {
        Command::InterruptEvenIfSettled(_) => events.iter().any(is_claimed),
        Command::Internal(command) => {
            matches!(
                command.as_ref(),
                InternalCommand::DelegatedTaskRemoteComplete { .. }
            ) && events.iter().any(is_delivery)
        }
        Command::Client(command) => match command.as_ref() {
            ClientCommand::NotificationDeliveryAccept(_)
            | ClientCommand::DelegatedTaskWakePolicy(_) => true,
            ClientCommand::MessageDispatch(_)
            | ClientCommand::QueuedRunCancel(_)
            | ClientCommand::RunInterrupt(_)
            | ClientCommand::QueuedMessagePromoteToSteer(_) => events.iter().any(is_claimed),
            command => policy::is_unobserved_acknowledgement(command),
        },
    }
}

/// A steer that found its place, or a handoff that will not happen.
fn lets_queue_go_on(command: &Command) -> bool {
    if let Some(message) = policy::message(command) {
        return set(&message.steer_follow_up_of_run_id).is_some();
    }
    let Command::Internal(command) = command else {
        return false;
    };
    matches!(
        command.as_ref(),
        InternalCommand::ThreadHandoffUpdate { expected: Some(expected), handoff, .. }
            if expected == "pending"
                && matches!(handoff.as_deref(), None | Some(ThreadHandoff::Variant3(_)))
    )
}
