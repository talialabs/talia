//! The orchestration records, under the short names the orchestration crates use.
//!
//! Two parts are final: the event envelope ([`Event`], [`EventBody`]) and the id
//! formats ([`derive`]). [`records`] and [`ids`] are placeholders until
//! `talia-contracts` lands; then they become `pub use` lines with the same names,
//! and code written against the names keeps compiling.

pub mod derive;
mod event;
pub mod ids;
mod projection;
pub mod records;
mod time;

pub use event::{Event, EventBody, EventDraft, StoredEvent};
pub use ids::*;
pub use projection::{RecordField, ThreadRecords};
pub use records::*;
pub use time::Timestamp;
