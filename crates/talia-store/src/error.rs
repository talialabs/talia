use std::path::PathBuf;

/// What can go wrong with the database. Messages that reach a user are
/// written to say what to do.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),

    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    /// The migration history is one this build cannot continue, or a
    /// migration could not run.
    #[error("{0}")]
    Migration(String),

    /// The copy that is made before migrating could not be.
    #[error("{0}")]
    Backup(String),

    /// SQLite reports the file as damaged or as not a database.
    #[error(
        "The database at {path} is damaged: {source}. Stop every server that uses it, move \
         {path}, {path}-wal and {path}-shm aside, then restore a backup or start again."
    )]
    Damaged {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },

    /// The database file is gone but what is left of it shows it existed.
    #[error(
        "The database at {path} is missing, but {reason}. Restore the database, or move the \
         leftover files aside to start a new one."
    )]
    MissingDatabase { path: PathBuf, reason: String },

    /// Another server holds the database.
    #[error("A server is already running against {0}. Stop it, or use a different home directory.")]
    ServerAlreadyRunning(PathBuf),

    /// The lock file was replaced while the lock was being taken.
    #[error("The server lock at {0} was replaced while it was being taken; try again.")]
    LockReplaced(PathBuf),

    /// A transaction's closure left the connection outside its transaction.
    #[error("the transaction was ended inside its closure")]
    TransactionEnded,

    #[error("the database closure panicked: {0}")]
    Panicked(String),

    /// The store was closed before the work could run.
    #[error("the database is closed")]
    Closed,
}

impl Error {
    pub(crate) fn io(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> Error {
        let context = context.into();
        move |source| Error::Io { context, source }
    }

    /// Whether another connection held a lock for longer than the busy
    /// timeout, so the same work may succeed later.
    pub fn is_busy(&self) -> bool {
        matches!(self, Error::Sqlite(error) if is_busy(error))
    }
}

pub(crate) fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

pub(crate) fn is_damaged(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
