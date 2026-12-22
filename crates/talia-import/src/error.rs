use std::io;
use std::path::{Path, PathBuf};

use talia_kernel::ReadError;

/// Why nothing was imported. The messages are for the person who asked for it
/// and say what to do.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("There is no data to import at {0}: it has no userdata/statev2.sqlite.")]
    NoSource(PathBuf),

    #[error(
        "The data at {home} is from an older version (database migration {found}; talia imports \
         {oldest} to {newest}). Update the app it belongs to, start it once, then import again."
    )]
    TooOld {
        home: PathBuf,
        found: String,
        oldest: u32,
        newest: u32,
    },

    #[error(
        "The data at {home} is from a newer version than this talia knows (database migration \
         {found}; talia imports {oldest} to {newest}). Update talia, then import again."
    )]
    TooNew {
        home: PathBuf,
        found: u32,
        oldest: u32,
        newest: u32,
    },

    #[error("{0} is not the database of a server: {1}")]
    NotADatabase(PathBuf, String),

    #[error(
        "{0} and the data to import are the same folder or one is inside the other. Name another \
         folder with --to."
    )]
    Overlap(PathBuf),

    #[error(
        "{0} is not empty. Name another folder with --to, or use --replace: that keeps what is \
         there as a backup beside the new data."
    )]
    NotEmpty(PathBuf),

    #[error("A talia is running on {0}. Stop it, then import again.")]
    InUse(PathBuf),

    #[error("The import needs about {needed} free at {at}, and {free} are free.")]
    NoSpace {
        at: PathBuf,
        needed: String,
        free: String,
    },

    #[error(
        "The database at {0} was left by a crash in a state that cannot be read without changing \
         it. Start the app it belongs to once, then import again."
    )]
    NeedsRecovery(PathBuf),

    #[error("Could not copy the database at {path}: {source}")]
    Copy {
        path: PathBuf,
        source: talia_store::rusqlite::Error,
    },

    #[error("The database at {0} changed while it was read. Import again.")]
    Changed(PathBuf),

    #[error("Could not {what} {path}: {source}")]
    File {
        what: &'static str,
        path: PathBuf,
        source: io::Error,
    },

    #[error(transparent)]
    Store(#[from] talia_store::Error),

    #[error("Could not stop the copied work: {}", in_full(&**.0))]
    Park(#[source] talia_kernel::Cause),
}

/// An error with what caused it.
pub(crate) fn in_full(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut inner = Some(error);
    while let Some(error) = inner {
        let cause = error.to_string();
        if !text.contains(&cause) {
            text = format!("{}: {cause}", text.trim_end_matches('.'));
        }
        inner = match error.downcast_ref() {
            Some(ReadError::Failed { cause }) => Some(&**cause),
            _ => error.source(),
        };
    }
    text
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) fn file<'a>(what: &'static str, path: &'a Path) -> impl FnOnce(io::Error) -> Error + 'a {
    move |source| Error::File {
        what,
        path: path.to_owned(),
        source,
    }
}

pub(crate) fn park(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::Park(talia_kernel::cause(error))
}
