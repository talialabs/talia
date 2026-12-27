//! After a restart every thread is shown as it is: nothing looks as if it still
//! ran, and the thread takes the next message
//! (`orchestration-v2/ProviderRuntimeRecoveryService.ts`).
//!
//! The same pass runs twice in a server's life: when it stops in order, and
//! when the next one starts, which is where the work of a killed process ends.
//! Running it again changes nothing, with upstream's one exception: a prompt that
//! waits to be sent again gets a new effect in place of the old one.
//!
//! Afterwards the server goes on with the runs that were cut off (`carry_on`),
//! unless the user switched that off.

mod carry_on;
mod continuation;
mod items;
mod names;
mod reconcile;
mod work;

use std::collections::HashMap;
use std::sync::Arc;

use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry};
use talia_kernel::{
    CancelEffects, Cause, CommandCommit, DelegationHooks, Dispatcher, EffectRequest, Env,
    EventSink, ImportedWork, OrchestrationRegistry, Outbox, ReadError, Reads, RecordFilter,
    Sessions, SettingsReader, StoredEffect, Write, cause,
};
use talia_model::*;

pub use carry_on::CarryOn;

/// Why threads are reconciled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Startup,
    Shutdown,
}

impl Trigger {
    fn name(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Shutdown => "shutdown",
        }
    }

    fn happened(self) -> &'static str {
        match self {
            Self::Startup => "restarted",
            Self::Shutdown => "shut down",
        }
    }
}

/// What failed (`ProviderRuntimeRecoveryError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    ReadProjections,
    Reconcile,
    DrainOutbox,
}

impl std::fmt::Display for Operation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ReadProjections => "read-projections",
            Self::Reconcile => "reconcile",
            Self::DrainOutbox => "drain-outbox",
        })
    }
}

impl Operation {
    fn failed(
        self,
        thread_id: &ThreadId,
        error: impl std::error::Error + Send + Sync + 'static,
    ) -> RecoveryError {
        RecoveryError {
            operation: self,
            thread_id: Some(thread_id.clone()),
            cause: cause(error),
        }
    }

    fn broke(self, error: impl std::error::Error + Send + Sync + 'static) -> RecoveryError {
        RecoveryError {
            operation: self,
            thread_id: None,
            cause: cause(error),
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("Provider runtime recovery failed during {operation}.")]
pub struct RecoveryError {
    pub operation: Operation,
    pub thread_id: Option<ThreadId>,
    #[source]
    pub cause: Cause,
}

impl RecoveryError {
    /// Whether only a record of the one thread is to blame, and not the database.
    fn is_unreadable(&self) -> bool {
        let read = self.cause.downcast_ref::<ReadError>();
        self.operation == Operation::ReadProjections
            && self.thread_id.is_some()
            && read.is_some_and(ReadError::is_unreadable)
    }
}

/// A thread whose records cannot be read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unreadable {
    /// It stays as it is, and the others are ended.
    Skip,
    /// The pass ends there and names it.
    Report,
}

/// What a pass did, for the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub terminalized_runs: usize,
    pub stopped_sessions: usize,
    pub closed_requests: usize,
    /// Without those of threads where nothing but effects was left over: the
    /// log does not say how many that were.
    pub retired_effects: usize,
    pub requeued_effects: usize,
}

pub struct Recovery {
    env: Env,
    reads: Arc<dyn Reads>,
    sink: Arc<dyn EventSink>,
    outbox: Arc<dyn Outbox>,
    settings: Arc<dyn SettingsReader>,
}

impl Recovery {
    pub fn new(
        env: Env,
        reads: Arc<dyn Reads>,
        sink: Arc<dyn EventSink>,
        outbox: Arc<dyn Outbox>,
        settings: Arc<dyn SettingsReader>,
    ) -> Self {
        Self {
            env,
            reads,
            sink,
            outbox,
            settings,
        }
    }

    /// When the server starts, before any worker claims an effect.
    pub async fn recover(&self) -> Result<Summary, RecoveryError> {
        self.reconcile(Trigger::Startup).await
    }

    /// As [`Self::recover`], for whoever has to know of every thread: it fails at
    /// the first one that cannot be read, and names it.
    pub async fn recover_all(&self) -> Result<Summary, RecoveryError> {
        self.pass(Trigger::Startup, Unreadable::Report).await
    }

    /// Before the sessions stop: notes which runs were still going, because
    /// afterwards nobody can tell (`prepareForShutdown`). A thread that fails is
    /// logged and does not hold up the others.
    pub async fn prepare_for_shutdown(&self) -> Result<(), RecoveryError> {
        let settings = self.settings.current();
        let anywhere = settings.continue_threads_after_server_update
            || settings
                .project_settings_overrides
                .values()
                .any(|project| project.continue_threads_after_server_update == Some(true));
        if !anywhere {
            return Ok(());
        }
        let threads = self.reads.threads_to_recover().await;
        for thread_id in threads.map_err(|error| Operation::Reconcile.broke(error))? {
            if let Err(error) = self.prepare_thread(&thread_id, &settings).await {
                tracing::warn!(%thread_id, error = %error.cause,
                    "Failed to prepare a restart continuation");
            }
        }
        Ok(())
    }

    async fn prepare_thread(
        &self,
        thread_id: &ThreadId,
        settings: &ServerSettings,
    ) -> Result<(), RecoveryError> {
        let records = self.load(thread_id).await?;
        if !continues(settings, &records.thread.project_id) {
            return Ok(());
        }
        let records = self.rewind_unaccepted_runs(records).await?;
        let now = self.env.now();
        let run = continuation::run_to_continue(&records, &records.provider_sessions, now);
        let Some(run) = run else {
            return Ok(());
        };
        let command_id = reconcile::command_id(&format!("command:restart-prepare:{}", run.id));
        let effect = reconcile::continuation_effect(thread_id, run, command_id.clone(), 0);
        let write = Write {
            command_id: Some(command_id),
            effects: vec![effect],
            ..Write::default()
        };
        let written = self.sink.write(write).await;
        written.map_err(|error| Operation::Reconcile.failed(thread_id, error))?;
        Ok(())
    }

    /// Ends what the last process left open, thread by thread, then the effects
    /// that no thread led to. A thread with a record that cannot be read is logged
    /// and does not keep the others, or the server, from starting.
    pub async fn reconcile(&self, trigger: Trigger) -> Result<Summary, RecoveryError> {
        self.pass(trigger, Unreadable::Skip).await
    }

    async fn pass(
        &self,
        trigger: Trigger,
        unreadable: Unreadable,
    ) -> Result<Summary, RecoveryError> {
        let settings = self.settings.current();
        let threads = self.reads.threads_to_recover().await;
        let threads = threads.map_err(|error| Operation::ReadProjections.broke(error))?;
        let mut summary = Summary::default();
        let mut resends = Vec::new();
        let mut stopped = HashMap::new();
        for thread_id in threads {
            let decided = async {
                let records = self.load(&thread_id).await?;
                let continues = continues(&settings, &records.thread.project_id);
                let live: Vec<ProviderSession> = {
                    let sessions = records.provider_sessions.iter();
                    sessions.filter(|s| items::is_live(s)).cloned().collect()
                };
                let decision = self.decide(records, trigger, continues, &stopped).await?;
                Ok::<_, RecoveryError>((live, decision))
            };
            // A thread's events are written after its last read.
            let (live, decision) = match decided.await {
                Err(error) if unreadable == Unreadable::Skip && error.is_unreadable() => {
                    tracing::warn!(%thread_id, error = %error.cause,
                        "a thread with a record that cannot be read was left as it is");
                    continue;
                }
                decided => decided?,
            };
            summary.terminalized_runs += decision.terminalized_runs;
            summary.stopped_sessions += decision.stopped_sessions;
            summary.closed_requests += decision.closed_requests;
            resends.extend(decision.resends.iter().cloned());
            summary.retired_effects += self.commit(&thread_id, decision).await?;
            stopped.extend(
                live.into_iter()
                    .map(|session| (session.id.clone(), session)),
            );
        }
        let drained = self.outbox.reconcile_after_process_loss().await;
        let (requeued, cancelled) = drained.map_err(|error| Operation::DrainOutbox.broke(error))?;
        summary.requeued_effects = requeued;
        summary.retired_effects += cancelled;
        // Only now: the line above cancels every start that is not settled,
        // also a resend the last stop left.
        if !resends.is_empty() {
            let write = Write {
                effects: resends,
                ..Write::default()
            };
            let written = self.sink.write(write).await;
            written.map_err(|error| Operation::Reconcile.broke(error))?;
        }
        Ok(summary)
    }

    /// Returns how many effects were cancelled.
    async fn commit(
        &self,
        thread_id: &ThreadId,
        decision: reconcile::Decision,
    ) -> Result<usize, RecoveryError> {
        let bound_to_process = EffectRequest::types().filter(|t| !EffectRequest::is_replay_safe(t));
        let mut cancel = CancelEffects {
            thread_ids: Vec::new(),
            kinds: bound_to_process.collect(),
            reason: decision.detail,
        };
        let failed = |error| Operation::Reconcile.failed(thread_id, error);
        if decision.events.is_empty() {
            cancel.thread_ids.push(thread_id.clone());
            let write = Write {
                cancel_effects: Some(cancel),
                ..Write::default()
            };
            self.sink.write(write).await.map_err(failed)?;
            return Ok(0);
        }
        let commit = CommandCommit {
            command_id: decision.command_id,
            thread_id: thread_id.clone(),
            command_type: "provider-runtime.reconcile",
            accepted_at: decision.now,
            events: decision.events,
            effects: decision.effects,
            cancel_effects: Some(cancel),
            delegated_completion_only_run: None,
        };
        let committed = self.sink.commit_command(commit).await.map_err(failed)?;
        Ok(committed.cancelled_effects)
    }

    async fn load(&self, thread_id: &ThreadId) -> Result<ThreadRecords, RecoveryError> {
        let read = self.reads.recovery_records(thread_id).await;
        read.map_err(|error| Operation::ReadProjections.failed(thread_id, error))
    }

    async fn read(
        &self,
        thread_id: &ThreadId,
        field: RecordField,
        filter: RecordFilter,
    ) -> Result<ThreadRecords, RecoveryError> {
        let fields = [field];
        let read = self.reads.thread_records(thread_id, &fields, filter);
        read.await
            .map_err(|error| Operation::ReadProjections.failed(thread_id, error))
    }

    async fn effects_of(
        &self,
        command: &str,
        thread_id: &ThreadId,
    ) -> Result<Vec<StoredEffect>, RecoveryError> {
        let command = reconcile::command_id(command);
        let effects = self.reads.command_effects(&command).await;
        effects.map_err(|error| Operation::Reconcile.failed(thread_id, error))
    }
}

/// `continueThreadsAfterServerUpdate`, which a project can set for itself.
fn continues(settings: &ServerSettings, project_id: &ProjectId) -> bool {
    let project = settings.project_settings_overrides.get(project_id);
    project
        .and_then(|project| project.continue_threads_after_server_update)
        .unwrap_or(settings.continue_threads_after_server_update)
}

/// Needs a place in the server's list after the sessions and before whatever
/// runs turns, the engine included: stop hooks run in reverse, so the workers
/// have stopped by then and the sessions have not.
pub struct RecoveryFeature;

impl Feature for RecoveryFeature {
    fn name(&self) -> &'static str {
        "recovery"
    }

    fn register(&self, app: &mut Registry) {
        // `continueThreadsAfterServerUpdate` is obeyed.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["threadRestartContinuation"]);
        let env = app.needs::<Env>();
        let reads = app.needs::<dyn Reads>();
        let sink = app.needs::<dyn EventSink>();
        let outbox = app.needs::<dyn Outbox>();
        let settings = app.needs::<dyn SettingsReader>();
        let sessions = app.wants::<dyn Sessions>();
        let carry_on = CarryOn {
            env: env.clone(),
            reads: reads.clone(),
            settings: settings.clone(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            delegation: app.wants::<dyn DelegationHooks>(),
            imported: app.wants::<dyn ImportedWork>(),
            sessions: sessions.clone(),
        };
        app.effect("provider-runtime.continue", Arc::new(carry_on));
        let recovery = move || {
            Recovery::new(
                env.get().as_ref().clone(),
                Arc::clone(reads.get()),
                Arc::clone(sink.get()),
                Arc::clone(outbox.get()),
                Arc::clone(settings.get()),
            )
        };
        let at_start = recovery.clone();
        app.on_start(Phase::Recover, move |_stopping| {
            let recovery = at_start();
            async move {
                let summary = recovery.recover().await?;
                if summary != Summary::default() {
                    tracing::info!(?summary, "ended what the last server process left open");
                }
                Ok(())
            }
        });
        app.on_stop(move || {
            let recovery = recovery();
            let sessions = sessions.clone();
            async move {
                // Upstream skips the reconciliation after this fails and leaves
                // it to the next start; ending the work now is never wrong.
                if let Err(error) = recovery.prepare_for_shutdown().await {
                    tracing::warn!(%error, cause = %error.cause, "could not prepare the stop");
                }
                if let Some(sessions) = sessions.get() {
                    sessions.shutdown().await;
                }
                recovery.reconcile(Trigger::Shutdown).await?;
                Ok(())
            }
        });
    }
}
