use std::sync::Arc;

use async_trait::async_trait;
use talia_model::*;

use crate::effect::{EffectRequest, PendingEffect};
use crate::env::Env;
use crate::error::{Cause, DispatchError};
use crate::lock::{Place, ThreadGuard};
use crate::ports::Overlay;
use crate::reads::{Reads, RecordFilter};
use crate::sink::CancelEffects;
use crate::tables::CommandTable;

/// Decides one or more command types: one `dispatch*` closure of upstream's
/// `makeOrchestrator`. Services it needs are fields, taken at registration.
///
/// The engine holds the command's locks during the call. The handler writes
/// nothing; what it adds to the plan is committed together, or not at all when
/// it returns an error.
#[async_trait]
pub trait CommandHandler: Send + Sync {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError>;

    /// Called before the engine takes the locks of a command a caller sent, for
    /// what must wait for work that needs those locks itself. Not called for
    /// nested commands or under a lock the caller holds. A refusal here is not
    /// recorded. What waits for more than a read leaves its `place` first.
    async fn before_locks(
        &self,
        _reads: &dyn Reads,
        _command: &Command,
        _place: &mut Place,
    ) -> Result<(), DispatchError> {
        Ok(())
    }
}

/// The outcome of a decision (upstream's `events` and `effects` refs).
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub events: Vec<Event>,
    pub effects: Vec<PendingEffect>,
    pub cancel_effects: Option<CancelEffects>,
    pub delegated_completion_only_run: Option<RunId>,
}

/// What a handler works with: the held lock, the reads and the growing plan.
pub struct Decide<'a> {
    pub plan: Plan,
    pub env: &'a Env,
    pub reads: &'a Arc<dyn Reads>,
    /// The caller's limit (`DispatchModeLimit`), for a handler that reads more
    /// than the thread's own modes. The engine copies it from the options.
    pub mode_limit: Option<(RuntimeMode, ProviderInteractionMode)>,
    /// `CanRememberProjectApproval`: false unless the caller may change
    /// settings.
    pub can_remember_project_approval: bool,
    /// Set by a handler around a nested `message.dispatch` that must leave a
    /// held queue held (`preserveQueueHold`).
    pub preserve_queue_hold: bool,
    /// Set by a handler around a nested `queued-run.cancel` that settles the
    /// thread: a cancelled wake takes its whole cohort of delegated results
    /// along (`disposes: "cohort"`).
    pub dispose_whole_cohort: bool,
    /// Set by `thread.auto-settle` around its nested `thread.settle`
    /// (`dispatchThreadMutation`'s origin): a delegate keeps the session that
    /// holds a background compaction for a follow-up.
    pub auto_settle: bool,
    /// The live threads that an archive, unarchive or delete takes along,
    /// parents before their children. The engine found them and holds their
    /// locks. Empty for other commands.
    pub cascade: Vec<ThreadId>,
    lock: &'a ThreadGuard,
    overlay: &'a Arc<dyn Overlay>,
    commands: &'a CommandTable,
}

impl<'a> Decide<'a> {
    pub fn new(
        lock: &'a ThreadGuard,
        env: &'a Env,
        reads: &'a Arc<dyn Reads>,
        overlay: &'a Arc<dyn Overlay>,
        commands: &'a CommandTable,
    ) -> Self {
        Self {
            plan: Plan::default(),
            env,
            reads,
            mode_limit: None,
            can_remember_project_approval: false,
            preserve_queue_hold: false,
            dispose_whole_cohort: false,
            auto_settle: false,
            cascade: Vec::new(),
            lock,
            overlay,
            commands,
        }
    }

    pub fn lock(&self) -> &'a ThreadGuard {
        self.lock
    }

    pub fn now(&self) -> Timestamp {
        self.env.now()
    }

    /// Adds an event with a new id (upstream's `emit`).
    pub fn emit(&mut self, draft: EventDraft) {
        let event = draft.with_id(self.env.event_id());
        self.plan.events.push(event);
    }

    /// Adds an effect with the id `effect:<command id>:<what>`.
    pub fn effect(&mut self, command: &Command, what: &str, request: EffectRequest) {
        self.plan.effects.push(PendingEffect {
            id: format!("effect:{}:{what}", command.command_id()),
            command_id: command.command_id().clone(),
            thread_id: command.thread_id().clone(),
            request,
            available_at: None,
        });
    }

    /// Stored records, as they were before this command.
    pub async fn records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, DispatchError> {
        let read = self
            .reads
            .records_as_stored(thread_id, fields, filter)
            .await;
        read.map_err(|error| DispatchError::Projection {
            thread_id: thread_id.clone(),
            cause: Some(crate::error::cause(error)),
        })
    }

    /// Stored records with this plan's events applied
    /// (`getProjectionWithPendingEvents`, `Orchestrator.ts:2329-2360`). When this
    /// plan creates the thread, the records come from the plan alone.
    pub async fn records_with_pending(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, DispatchError> {
        let created = self.plan.events.iter().find_map(|event| match &event.body {
            EventBody::ThreadCreated(thread) if thread.id == *thread_id => Some(thread),
            _ => None,
        });
        let mut records = match created {
            Some(thread) => ThreadRecords::of(thread.as_ref().clone()),
            None => self.records(thread_id, fields, filter).await?,
        };
        self.overlay.apply(&mut records, &self.plan.events);
        Ok(records)
    }

    /// Decides another command into the same plan: `thread.create` with a first
    /// message, `thread.auto-settle` as `thread.settle`. It must be for a thread
    /// whose lock is held.
    pub async fn nested(&mut self, command: &Command) -> Result<(), DispatchError> {
        let handler = self.commands.get(command.kind()).cloned();
        let Some(handler) = handler else {
            return Err(self.reject(
                command,
                format!("{} is not available on this server yet", command.kind()),
            ));
        };
        handler.decide(self, command).await
    }

    pub fn reject(&self, command: &Command, why: impl Into<String>) -> DispatchError {
        DispatchError::rejected(command, why)
    }

    pub fn fail(&self, command: &Command, error: Cause) -> DispatchError {
        DispatchError::failed(command, error)
    }
}
