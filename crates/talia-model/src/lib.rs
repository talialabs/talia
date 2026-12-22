//! The orchestration records under the short names the orchestration crates use,
//! and three things `talia-contracts` cannot generate well:
//!
//! - [`Event`] and [`EventBody`]: one type for all 50 event types, with the
//!   shared fields outside the payload.
//! - [`Command`]: what a client may send and what only the server issues.
//! - [`derive`]: the ids upstream computes from other ids.

mod command;
pub mod derive;
mod event;
mod projection;
mod records;

pub use command::{
    Command, InternalCommand, LinkRequestWake, RemoteOutcome, SubagentStopped, WatchReading,
    WatchWake,
};
pub use event::{Event, EventBody, EventDraft, StoredEvent};
pub use projection::{RecordField, ThreadRecords};
pub use records::*;
