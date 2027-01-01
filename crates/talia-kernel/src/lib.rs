//! The interfaces between the orchestration crates. No behaviour lives here.
//!
//! One command, start to end:
//!
//! 1. `talia-engine` implements [`Dispatcher`]. It takes the locks, checks the
//!    receipt, and calls the [`CommandHandler`] registered for the command type.
//! 2. The handler reads through [`Reads`] and fills a [`Plan`] in its
//!    [`Decide`] context: events to append, effects to run later. It changes
//!    nothing itself.
//! 3. The engine commits the plan with [`EventSink::commit_command`]: receipt,
//!    events, read tables and effect rows in one transaction, then publishes.
//! 4. [`EffectHandler`]s run the effects (start the turn, interrupt it, …), and
//!    [`Reactor`]s follow the published events.
//!
//! Work that is not a command (a turn that streams) writes through
//! [`EventSink::write`] with a [`Guard`] against state that moved on.
//!
//! `docs/design/plan.md` says which crate implements what.

mod decide;
mod effect;
mod env;
mod error;
mod handoffs;
mod launches;
mod lock;
mod log_runs;
mod moves;
mod outbox;
mod ports;
mod reactor;
mod reads;
mod secrets;
mod sink;
mod tables;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use decide::{CommandHandler, Decide, Plan};
pub use effect::{
    EffectError, EffectHandler, EffectRequest, Lane, PendingEffect, SessionTransition,
    SubagentTarget, TitleKind,
};
pub use env::Env;
pub use error::{Cause, DispatchError, cause};
pub use handoffs::*;
pub use launches::*;
pub use lock::{KeyedLocks, Place, ThreadGuard};
pub use log_runs::LogRuns;
pub use moves::{PendingUploads, ThreadImport, ThreadMoves};
pub use outbox::{ClaimedEffect, Outbox};
pub use ports::*;
pub use reactor::{EventFilter, Reactor};
pub use reads::{
    EffectStatus, FolderUser, ItemTail, ReadError, Reads, RecentRuns, RecordFilter, RemoteResult,
    RoutableSubagent, SettledSubagents, StoredEffect, TurnStartContext, Unreadable,
};
pub use secrets::{
    SecretReader, SecretUnresolved, carry_secret, drop_instance_secrets, encode_update_secrets,
    encode_variable_secrets, instance_references, read_secret, require_secret, resolve_instance,
    secret_label, secret_reference, unreadable_instance,
};
pub use sink::{
    CancelEffects, CommandCommit, CommandReceipt, Committed, EventSink, EventStream, Guard,
    ReceiptStatus, RejectedCommand, SinkError, Subscription, WorkRecord, Write, Written,
};
pub use tables::{CommandTable, EffectTable, OrchestrationRegistry, ReactorList};
