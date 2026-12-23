//! Upstream's provider logs (`provider/EventNdjsonLogger.ts`): one file per
//! thread under `<state dir>/logs/provider/` with what an agent sent and was
//! sent, for a report of a fault.
//!
//! Such a file is sent along with a report, so every record is cut down and
//! has its secrets taken out before it is written (`record.rs`, `redact.rs`).
//! Writing never holds up the caller: records wait in a bounded batch that one
//! task writes, and are dropped and counted when it cannot keep up; a write
//! that fails, a full disk among them, is a warning and nothing more.

mod feature;
mod known;
mod native;
mod record;
mod redact;
mod retention;
mod sink;
mod store;

pub use feature::ProviderLogsFeature;
pub use native::{CodexThreads, Sink};
pub use record::{Stream, bound, should_persist, summarize, thread_log_path};
pub use redact::{Redactor, redact};
pub use store::{Limits, Store};
