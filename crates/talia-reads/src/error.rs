//! What a read can fail with inside its snapshot.

use talia_kernel::{ReadError, cause};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    /// An answer for the caller: no such thread, or a filter that is not built.
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Sqlite(#[from] talia_store::rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl From<Failure> for ReadError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Read(error) => error,
            other => ReadError::Failed {
                cause: cause(other),
            },
        }
    }
}
