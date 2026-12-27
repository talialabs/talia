//! What a read can fail with inside its snapshot.

use talia_kernel::{ReadError, Unreadable, cause};
use talia_store::rusqlite::Error as Sqlite;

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

impl Failure {
    /// The database works, but something in it is not what it should be.
    fn is_of_a_record(&self) -> bool {
        let error = match self {
            Self::Json(_) => return true,
            Self::Sqlite(error) | Self::Store(talia_store::Error::Sqlite(error)) => error,
            Self::Read(_) | Self::Store(_) => return false,
        };
        match error {
            Sqlite::FromSqlConversionFailure(..)
            | Sqlite::InvalidColumnType(..)
            | Sqlite::Utf8Error(..)
            | Sqlite::IntegralValueOutOfRange(..) => true,
            // What SQLite's own JSON functions say.
            Sqlite::SqliteFailure(_, Some(text)) => text == "malformed JSON",
            _ => false,
        }
    }
}

impl From<Failure> for ReadError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Read(error) => error,
            unreadable if unreadable.is_of_a_record() => ReadError::Failed {
                cause: cause(Unreadable(cause(unreadable))),
            },
            other => ReadError::Failed {
                cause: cause(other),
            },
        }
    }
}
