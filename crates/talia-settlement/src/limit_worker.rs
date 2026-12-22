//! What waits for a usage limit to reset and then goes on
//! (`UsageLimitRecoveryWorker.ts`, and `Orchestrator.ts`
//! `autoArmLimitRecovery`). Everything it knows is stored with the threads, so
//! a server that starts again goes on where the last one stopped.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use talia_app::{Need, Want};
use talia_contracts::OrchestrationV2LimitRecoveryUpdate;
use talia_kernel::{
    Cause, DispatchOptions, Dispatched, Dispatcher, Env, EventFilter, EventSink, Reactor, Reads,
    RecordFilter, SettingsReader, cause,
};
use talia_model::{
    ClientCommand, Command, CommandId, EventBody, MessageId, RecordField, StoredEvent, ThreadId,
    Timestamp, TurnItem,
};
use talia_store::Store;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::limits::{self, Asked, Step};
use crate::service::lock;

/// How often it looks (`Scheduler.ts`).
const TICK: Duration = Duration::from_secs(5);

/// How long it trusts that nothing is due (`DueHint.ts`), for a write that told
/// it nothing.
const HINT_MAX_AGE_MS: i64 = 10 * 60 * 1_000;

/// The services recovery is built from.
#[derive(Clone)]
pub struct RecoveryServices {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sink: Need<dyn EventSink>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub settings: Need<dyn SettingsReader>,
    /// Threads another server still works with are left to it.
    pub imported: Want<dyn talia_kernel::ImportedWork>,
}

/// When there is next something to do, so that an idle tick reads nothing
/// (`DueHint.ts`).
#[derive(Debug, Default)]
struct DueHint {
    version: u64,
    /// `(due at, looked at)`
    hint: Option<(i64, i64)>,
}

impl DueHint {
    fn invalidate(&mut self) {
        self.version += 1;
        self.hint = None;
    }

    fn is_idle(&self, now_ms: i64) -> bool {
        self.hint
            .is_some_and(|(due, looked)| due > now_ms && now_ms - looked < HINT_MAX_AGE_MS)
    }

    fn record(&mut self, read_version: u64, due_at_ms: i64, now_ms: i64) {
        if read_version == self.version {
            self.hint = Some((due_at_ms, now_ms));
        }
    }
}

struct Inner {
    services: RecoveryServices,
    hint: Mutex<DueHint>,
    stopping: CancellationToken,
    tasks: TaskTracker,
}

/// Usage-limit recovery of one server.
#[derive(Clone)]
pub struct LimitRecovery(Arc<Inner>);

impl LimitRecovery {
    #[must_use]
    pub fn new(services: RecoveryServices) -> Self {
        Self(Arc::new(Inner {
            services,
            hint: Mutex::default(),
            stopping: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }))
    }

    pub fn start(&self) {
        let mut changes = self.0.services.settings.get().changes();
        let recovery = self.clone();
        self.spawn(async move {
            while changes.next().await.is_some() {
                lock(&recovery.0.hint).invalidate();
            }
        });
        let recovery = self.clone();
        self.spawn(async move {
            let clock = Arc::clone(&recovery.0.services.env.get().clock);
            loop {
                clock.sleep(TICK).await;
                recovery.sweep().await;
            }
        });
    }

    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let stopping = self.0.stopping.clone();
        self.0.tasks.spawn(async move {
            stopping.run_until_cancelled_owned(work).await;
        });
    }

    pub async fn stop(&self) {
        self.0.stopping.cancel();
        self.0.tasks.close();
        self.0.tasks.wait().await;
    }

    /// One tick: arms what a limit stopped and continues what is due.
    pub async fn sweep(&self) {
        if let Err(error) = self.try_sweep().await {
            tracing::warn!(%error, "looking for threads to resume after a usage limit failed");
        }
    }

    fn asked(&self, now: Timestamp) -> Asked {
        let settings = self.0.services.settings.get().current();
        Asked {
            now,
            auto_resume: settings.auto_resume_limited_threads,
            snooze: settings.snooze_limited_threads,
            include_pending_resumes: false,
        }
    }

    async fn try_sweep(&self) -> Result<(), Cause> {
        let now = self.0.services.env.get().now();
        let now_ms = now.epoch_millis();
        let read_version = {
            let hint = lock(&self.0.hint);
            if hint.is_idle(now_ms) {
                return Ok(());
            }
            hint.version
        };
        let asked = self.asked(now);
        let store = self.0.services.store.get();
        let found = store
            .read(move |conn| limits::limited(conn, None, asked))
            .await
            .map_err(cause)?;
        let mut acted = false;
        for limited in found {
            let Some(step) = limited.step(asked.auto_resume, now_ms, asked.snooze) else {
                continue;
            };
            let id = &limited.thread.id;
            let imported = self.0.services.imported.get();
            if limits::is_the_others(imported, &limited) && !self.asked_here(&step).await? {
                continue;
            }
            acted = true;
            let done = match &step {
                Step::Arm { .. } => self.arm(id, &step).await,
                Step::Resume { message_id, .. } => self.resume(id, &step, message_id).await,
            };
            if let Err(error) = done {
                let why = std::error::Error::source(&*error).map(ToString::to_string);
                let why = why.unwrap_or_default();
                tracing::warn!(thread = %id, %error, %why, "usage-limit recovery failed");
            }
        }
        // A sweep that acted, or failed to, looks again on the next tick.
        if acted {
            return Ok(());
        }
        let wake = store
            .read(move |conn| limits::wake_at(conn, now))
            .await
            .map_err(cause)?;
        lock(&self.0.hint).record(read_version, wake.unwrap_or(i64::MAX), now_ms);
        Ok(())
    }

    fn new_command_id(&self, name: &str) -> Result<CommandId, Cause> {
        let uuid = self.0.services.env.get().uuids.v4();
        let id = talia_prims::ids::command("usage-limit-recovery", name, &uuid);
        CommandId::try_from(id).map_err(cause)
    }

    async fn dispatch(&self, command: ClientCommand) -> Result<Dispatched, Cause> {
        let dispatcher = self.0.services.dispatcher.get();
        dispatcher
            .dispatch(Command::from(command), DispatchOptions::default())
            .await
            .map_err(cause)
    }

    /// Whether the continuation is one the user asked this server for, after
    /// the import: what was recorded as waiting before is the other server's.
    async fn asked_here(&self, step: &Step) -> Result<bool, Cause> {
        let Step::Resume {
            request_id: Some(request_id),
            ..
        } = step
        else {
            return Ok(false);
        };
        let imported = self.0.services.imported.get();
        let Some(imported_at) = imported.and_then(|imported| imported.imported_at()) else {
            return Ok(false);
        };
        let sink = self.0.services.sink.get();
        let receipt = sink.receipt(request_id).await.map_err(cause)?;
        Ok(receipt.is_some_and(|receipt| receipt.accepted_at > imported_at))
    }

    /// `autoArmLimitRecovery`
    async fn arm(&self, id: &ThreadId, step: &Step) -> Result<(), Cause> {
        let Step::Arm {
            command_id,
            run_id,
            reset_at,
            auto_resume,
            snooze,
        } = step
        else {
            return Ok(());
        };
        let services = &self.0.services;
        let dispatcher = services.dispatcher.get();
        let guard = dispatcher.lock_thread(id).await;
        let found = services.reads.get().find_thread(id).await.map_err(cause)?;
        let Some(thread) = found else {
            return Ok(());
        };
        // Stop, or a choice of the user's, can commit after the sweep read it.
        if let Some(Some(recovery)) = &thread.limit_recovery
            && recovery.run_id == *run_id
            && recovery.reset_at == *reset_at
        {
            return Ok(());
        }
        // Arming never shortens a snooze the user chose.
        let reset = talia_prims::DateTimeUtc::parse(reset_at).map(|time| time.millis());
        let keeps_snooze = thread
            .snoozed_until
            .flatten()
            .zip(reset)
            .is_some_and(|(until, reset)| until.epoch_millis() > reset);
        let mut update = OrchestrationV2LimitRecoveryUpdate {
            run_id: run_id.clone(),
            reset_at: reset_at.clone(),
            auto_resume: Some(Some(*auto_resume)),
            snooze: Some(Some(*snooze && !keeps_snooze)),
        };
        // A command that was answered before cannot arm again.
        let receipt = services
            .sink
            .get()
            .receipt(command_id)
            .await
            .map_err(cause)?;
        let command_id = match receipt {
            Some(_) => self.new_command_id("retry-arm")?,
            None => command_id.clone(),
        };
        // A Stop that reached the run before its limit did had nothing to
        // disarm.
        if self.stop_reached(id, run_id).await? {
            update.auto_resume = Some(Some(false));
            update.snooze = Some(Some(false));
        }
        let command = limits::arm_command(command_id, id.clone(), update);
        let command = ClientCommand::ThreadMetadataUpdate(Box::new(command));
        dispatcher
            .dispatch_held(&guard, Command::from(command))
            .await
            .map_err(cause)?;
        Ok(())
    }

    /// `stopReachedRun`
    async fn stop_reached(
        &self,
        id: &ThreadId,
        run_id: &talia_model::RunId,
    ) -> Result<bool, Cause> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request"]),
            ..RecordFilter::default()
        };
        let records = self
            .0
            .services
            .reads
            .get()
            .thread_records(id, &[RecordField::TurnItems], filter)
            .await
            .map_err(cause)?;
        Ok(limits::stop_reached(&records.turn_items, run_id))
    }

    /// Sends the continuation. An answer the command already had means the
    /// message was refused and not stored: the thread then asks under a new id
    /// (`Orchestrator.ts`, the replay of a `message.dispatch`).
    async fn resume(
        &self,
        id: &ThreadId,
        step: &Step,
        message_id: &MessageId,
    ) -> Result<(), Cause> {
        let Step::Resume {
            run_id, request_id, ..
        } = step
        else {
            return Ok(());
        };
        if !self.dispatch(step.command(id)).await?.replayed {
            return Ok(());
        }
        let now = self.0.services.env.get().now();
        let asked = Asked {
            auto_resume: false,
            snooze: false,
            ..self.asked(now)
        };
        let only = id.clone();
        let store = self.0.services.store.get();
        let found = store
            .read(move |conn| limits::limited(conn, Some(&only), asked))
            .await
            .map_err(cause)?;
        let Some(recovery) = found
            .first()
            .and_then(|limited| limited.thread.limit_recovery.clone().flatten())
        else {
            return Ok(());
        };
        if !recovery.auto_resume
            || recovery.run_id != *run_id
            || recovery.request_id.clone().flatten() != *request_id
        {
            return Ok(());
        }
        let filter = RecordFilter::default();
        let records = self
            .0
            .services
            .reads
            .get()
            .thread_records(id, &[RecordField::Messages], filter)
            .await
            .map_err(cause)?;
        if records
            .messages
            .iter()
            .any(|message| message.id == *message_id)
        {
            return Ok(());
        }
        let update = OrchestrationV2LimitRecoveryUpdate {
            run_id: recovery.run_id,
            reset_at: recovery.reset_at,
            auto_resume: Some(Some(true)),
            snooze: Some(Some(false)),
        };
        let command =
            limits::arm_command(self.new_command_id("rotate-archive")?, id.clone(), update);
        self.dispatch(ClientCommand::ThreadMetadataUpdate(Box::new(command)))
            .await?;
        Ok(())
    }
}

/// Whether an event can make a thread one to look at, or change what is to be
/// done with it. Streaming items cannot.
fn affects_recovery(body: &EventBody) -> bool {
    match body {
        EventBody::RunCreated(_)
        | EventBody::RunUpdated(_)
        | EventBody::RuntimeRequestUpdated(_) => true,
        EventBody::TurnItemUpdated(item) => matches!(item.as_ref(), TurnItem::Error(_)),
        body => {
            let name = body.kind();
            name.starts_with("thread.") || name.starts_with("provider-session.")
        }
    }
}

#[async_trait]
impl Reactor for LimitRecovery {
    fn name(&self) -> &'static str {
        "usage-limit-recovery"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::WithTurnItems
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        affects_recovery(&event.event.body)
    }

    async fn handle(&self, _event: &StoredEvent) -> Result<(), Cause> {
        lock(&self.0.hint).invalidate();
        Ok(())
    }
}
