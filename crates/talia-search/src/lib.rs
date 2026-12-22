//! Searching threads (`orchestration-v2/ThreadSearch.ts`):
//! `orchestration.searchThreads` for clients and, through
//! [`talia_kernel::ThreadSearch`], an agent's `t3_thread_search`.
//!
//! A search never holds up another read: it takes turns with the other
//! searches for two of the store's readers, grades message text off the
//! runtime, and stops when its caller gives up.

mod feature;
mod js;
mod messages;
mod palette;
mod query;
mod read;
mod snippet;
mod subjects;
mod titles;
#[cfg(test)]
mod upstream_tests;

pub use feature::SearchFeature;

/// Why a search found nothing to answer with.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SearchError {
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Sqlite(#[from] talia_store::rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Decode(String),
    #[error("the search was cancelled")]
    Cancelled,
}
