use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use talia_model::*;

use crate::effect::PendingEffect;
use crate::error::Cause;

/// Appends events. Every write is one transaction that also updates the read
/// tables and the effect rows; its events are published after the commit, in
/// commit order. Implemented by `talia-log` (`EventSink.ts:95-330`).
///
/// The caller must not hold anything a reader of the published events waits
/// for: publishing is part of the call.
#[async_trait]
pub trait EventSink: Send + Sync {
    /// Commits a decided command, or returns the earlier result of the same
    /// command id with its events (`committed: false`). The engine also reads a
    /// replay this way.
    ///
    /// A plan with nothing in it is stored too: its receipt has the thread's last
    /// sequence (upstream's `insertIfAbsent` beside the sink).
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError>;

    /// Records that a command was refused, so a retry gets the same answer.
    async fn commit_rejected(&self, rejected: RejectedCommand)
    -> Result<CommandReceipt, SinkError>;

    /// Events that no command caused.
    async fn write(&self, write: Write) -> Result<Written, SinkError>;

    async fn receipt(&self, command_id: &CommandId) -> Result<Option<CommandReceipt>, SinkError>;

    /// Gives an item its place in the thread before it is written
    /// (`TurnItemPositionStore.allocate`): text that is held back until a
    /// paragraph is complete still comes before the items that began after it.
    /// An item that has a place keeps it. There is no default that does
    /// nothing, because text in the wrong order would go unnoticed.
    async fn reserve_turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
        _run_id: Option<&RunId>,
    ) -> Result<(), SinkError> {
        Err(SinkError::Write {
            event_count: 0,
            cause: Some(crate::error::cause(
                "EventSink::reserve_turn_item is not built yet",
            )),
        })
    }

    /// The last sequence of one thread, or of the log.
    async fn latest_sequence(&self, thread_id: Option<&ThreadId>) -> Result<i64, SinkError>;

    /// Stored events after a sequence, then live ones, without a gap or a
    /// repeat between the two.
    fn subscribe(&self, subscription: Subscription) -> EventStream;
}

pub type EventStream = BoxStream<'static, Result<Arc<StoredEvent>, SinkError>>;

#[derive(Clone, Debug)]
pub struct CommandCommit {
    pub command_id: CommandId,
    pub thread_id: ThreadId,
    pub command_type: &'static str,
    pub accepted_at: Timestamp,
    pub events: Vec<Event>,
    pub effects: Vec<PendingEffect>,
    pub cancel_effects: Option<CancelEffects>,
    /// See [`Write::delegated_completion_only`], for this run only.
    pub delegated_completion_only_run: Option<RunId>,
}

/// Cancels effects that have not finished and signals the running ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelEffects {
    /// Further threads besides the command's own.
    pub thread_ids: Vec<ThreadId>,
    /// Types as [`crate::EffectRequest::kind`] names them.
    pub kinds: Vec<&'static str>,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct Committed {
    pub receipt: CommandReceipt,
    pub events: Vec<Arc<StoredEvent>>,
    /// False when the command id had been handled before.
    pub committed: bool,
    pub cancelled_effects: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptStatus {
    Accepted,
    Rejected,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandReceipt {
    pub command_id: CommandId,
    pub thread_id: ThreadId,
    pub command_type: String,
    pub accepted_at: Timestamp,
    pub result_sequence: i64,
    pub status: ReceiptStatus,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RejectedCommand {
    pub command_id: CommandId,
    pub thread_id: ThreadId,
    pub command_type: &'static str,
    pub rejected_at: Timestamp,
    pub error: String,
}

/// A write that is not a command. `..Write::default()` fills the rest.
#[derive(Default)]
pub struct Write {
    pub events: Vec<Event>,
    pub effects: Vec<PendingEffect>,
    pub cancel_effects: Option<CancelEffects>,
    pub command_id: Option<CommandId>,
    pub guard: Guard,
    /// Write nothing if another thread owns this native session.
    pub unless_native_thread_owned: Option<Box<ProviderThread>>,
    /// Leave out cancellations of requests that are no longer pending.
    pub guard_pending_request_cancellations: bool,
    /// Every `provider-thread.updated` keeps the stored `contextUsage`.
    pub keep_stored_context_usage: bool,
    /// Every `run.updated` changes only `delegatedCompletion` of the stored run.
    pub delegated_completion_only: bool,
    pub skip_unchanged_node: bool,
    pub move_turn_item_to_end: Option<TurnItemId>,
    /// This item, when it is new, goes ahead of the other items of the run
    /// (`placement: "run_start"` of `TurnItemPositionStore.ts`).
    pub turn_item_at_run_start: Option<(RunId, TurnItemId)>,
}

/// What must still hold inside the transaction. Otherwise nothing is written
/// and [`Written::committed`] is false.
#[derive(Default)]
pub enum Guard {
    #[default]
    None,
    /// Checked on the writer thread inside the transaction: no database, no lock.
    OnlyIf(Box<dyn FnOnce() -> bool + Send>),
    RunCurrent {
        thread_id: ThreadId,
        run_id: RunId,
        attempt_id: RunAttemptId,
        status: RunStatus,
        /// Also refuse while the first item is stored without the second.
        unless_interrupt_requested: Option<(TurnItemId, TurnItemId)>,
    },
    ProviderThreadOwner {
        provider_thread_id: ProviderThreadId,
        run_id: RunId,
        attempt_id: RunAttemptId,
        last_run_ordinal: u64,
    },
    ProviderThreadUnchanged(Box<ProviderThread>),
    TurnItemUnchanged(Box<TurnItem>),
    SubagentUnchanged(Box<Subagent>),
    /// The stored record did not end after `at`, when an older snapshot of it was
    /// taken: written late, that would open the ended work again.
    NotEndedAfter {
        record: WorkRecord,
        at: Timestamp,
    },
}

/// A record that is at work and then ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkRecord {
    Node(NodeId),
    Subagent(NodeId),
    TurnItem(TurnItemId),
    ProviderTurn(ProviderTurnId),
}

#[derive(Clone, Debug, Default)]
pub struct Written {
    pub committed: bool,
    pub events: Vec<Arc<StoredEvent>>,
}

/// Which events to receive.
#[derive(Clone, Debug, Default)]
pub struct Subscription {
    pub thread_id: Option<ThreadId>,
    pub after_sequence: i64,
    /// Ends here instead of following live events.
    pub through_sequence: Option<i64>,
    pub kind: Option<&'static str>,
    pub filter: crate::reactor::EventFilter,
    /// For a client: the stream fails instead of growing without limit. A
    /// background worker leaves this off, it must not lose its subscription.
    pub bounded: bool,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum SinkError {
    #[error("Failed to write {event_count} orchestration V2 event(s).")]
    Write {
        event_count: usize,
        #[source]
        cause: Option<Cause>,
    },
    #[error("{}", stream_failed(thread_id.as_ref()))]
    Stream {
        thread_id: Option<ThreadId>,
        #[source]
        cause: Option<Cause>,
    },
}

fn stream_failed(thread_id: Option<&ThreadId>) -> String {
    match thread_id {
        None => "Failed to stream orchestration V2 events.".into(),
        Some(id) => format!("Failed to stream orchestration V2 events for thread {id}."),
    }
}
