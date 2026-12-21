use talia_model::{ThreadId, TurnItemId};
use talia_store::rusqlite;

/// Why the fold could not write. The transaction it ran in must not commit.
#[derive(Debug, thiserror::Error)]
pub enum FoldError {
    /// `ProjectionStoreApplyEventError`.
    #[error("Failed to apply orchestration projection event {event_type}.")]
    Apply {
        event_type: &'static str,
        #[source]
        cause: Box<Cause>,
    },

    /// `TurnItemPositionStoreError`.
    #[error("Failed to allocate a position for turn item {turn_item_id} of thread {thread_id}.")]
    Position {
        thread_id: ThreadId,
        turn_item_id: TurnItemId,
        #[source]
        cause: Box<Cause>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum Cause {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Parse(#[from] talia_json::Error),
    /// `ProjectionStoreThreadNotFoundError`.
    #[error("No orchestration projection exists for thread {0}.")]
    ThreadNotFound(ThreadId),
    #[error("the fold for this event is not built yet")]
    NotBuilt,
}
