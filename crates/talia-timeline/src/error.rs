use talia_model::ThreadId;

/// Why a thread could not be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Thread {0} was not found.")]
    NotFound(ThreadId),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    /// A stored record that upstream's schema would not decode either.
    #[error("A stored record cannot be decoded: {0}")]
    Decode(#[from] serde_json::Error),
    /// The history cursor of a request is not one this server wrote.
    #[error("Invalid thread history cursor.")]
    InvalidCursor,
}

use talia_store::rusqlite;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A decoding failure that did not come from serde.
pub(crate) fn invalid(reason: impl std::fmt::Display) -> Error {
    Error::Decode(serde::de::Error::custom(reason))
}
