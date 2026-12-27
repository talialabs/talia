use std::io;
use std::path::{Path, PathBuf};

use talia_kernel::ReadError;
use talia_store::rusqlite::{ErrorCode, ffi};

use crate::space::NoSpace;

/// Why nothing was imported. The messages are for the person who asked for it
/// and say what to do.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("There is no data to import at {0}: it has no database in userdata.")]
    NoSource(PathBuf),

    #[error(
        "The data at {home} is from a newer version than this talia knows (database migration \
         {found}; talia knows up to {newest}), and has changed too much for it: {changed}. Update \
         talia, then import again."
    )]
    TooNew {
        home: PathBuf,
        found: u32,
        newest: u32,
        /// What talia needs and is not there as it knows it.
        changed: String,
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

    #[error(
        "{0} is a mounted folder of its own, which an import cannot exchange. Name another folder \
         with --to, or take the mount away."
    )]
    Mounted(PathBuf),

    #[error("A talia is running on {0}. Stop it, then import again.")]
    InUse(PathBuf),

    #[error("Another import into {0} is running. Wait until it has ended.")]
    Importing(PathBuf),

    #[error(
        "The new data at {0} has no database: something removed it. Nothing was changed. Import \
         again."
    )]
    NoDatabase(PathBuf),

    #[error(
        "{0} says what was imported before, and cannot be read. Without it an import could bring \
         back what somebody removed here. Nothing was changed. Put back the file from a backup, or \
         remove it if nothing was imported yet."
    )]
    UnreadableNote(PathBuf),

    #[error("{0}")]
    NoSpace(NoSpace),

    #[error(
        "The disk filled up while the import ran: something else took the space that was free \
         before. What was copied is removed again, and T3 Code's data is as it was. Free some \
         space and import again. ({0})"
    )]
    Filled(String),

    #[error(
        "The disk filled up while the import ran: something else took the space that was free \
         before. Every thread that came is whole, nothing that was here is changed, and T3 Code's \
         data is as it was. Free some space and import again: it goes on with the rest. ({0})"
    )]
    FilledHere(String),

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

    #[error("Could not rewrite the copy: {0}")]
    Rewrite(#[from] talia_store::RewriteError),

    #[error("Could not read the old threads: {0}")]
    OldThreads(#[from] crate::legacy::Error),

    #[error("Could not {what}: {}", in_full(&**.source))]
    Merge {
        what: &'static str,
        #[source]
        source: talia_kernel::Cause,
    },

    #[error("Could not stop the copied work: {}", in_full(&**.0))]
    Park(#[source] talia_kernel::Cause),
}

/// An error and what caused it, one after the other.
fn causes<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> impl Iterator<Item = &'a (dyn std::error::Error + 'static)> {
    std::iter::successors(Some(error), |error| match error.downcast_ref() {
        Some(ReadError::Failed { cause }) => Some(&**cause),
        _ => error.source(),
    })
}

/// An error with what caused it.
pub(crate) fn in_full(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    for cause in causes(error) {
        let cause = cause.to_string();
        if !text.contains(&cause) {
            text = format!("{}: {cause}", text.trim_end_matches('.'));
        }
    }
    text
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// A disk that is full is said as that, wherever it showed.
    pub(crate) fn or_filled(self) -> Self {
        let is_full = |cause: &(dyn std::error::Error + 'static)| {
            let of_file = cause.downcast_ref::<io::Error>();
            // An error of SQLite is around this one, and not always in sight.
            let of_database = cause.downcast_ref::<ffi::Error>();
            of_file.is_some_and(|error| error.kind() == io::ErrorKind::StorageFull)
                || of_database.is_some_and(|error| error.code == ErrorCode::DiskFull)
        };
        let is_filled = causes(&self).any(is_full);
        match is_filled {
            true => Self::Filled(in_full(&self)),
            false => self,
        }
    }
}

pub(crate) fn file<'a>(what: &'static str, path: &'a Path) -> impl FnOnce(io::Error) -> Error + 'a {
    move |source| Error::File {
        what,
        path: path.to_owned(),
        source,
    }
}

/// For an error with a [`cause`](talia_kernel::cause) around it.
pub(crate) fn merge(what: &'static str) -> impl FnOnce(talia_kernel::Cause) -> Error {
    move |source| Error::Merge { what, source }
}

pub(crate) fn park(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::Park(talia_kernel::cause(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of_sqlite(code: i32) -> talia_store::rusqlite::Error {
        talia_store::rusqlite::Error::SqliteFailure(ffi::Error::new(code), None)
    }

    #[test]
    fn a_full_disk_is_told_apart_wherever_it_shows() {
        let path = Path::new("/nowhere");
        let copy = |source| Error::Copy {
            path: path.to_owned(),
            source,
        };
        let full = || talia_store::Error::from(of_sqlite(ffi::SQLITE_FULL));
        for error in [
            file("write", path)(io::ErrorKind::StorageFull.into()),
            copy(of_sqlite(ffi::SQLITE_FULL)),
            full().into(),
            park(full()),
            merge("bring it")(talia_kernel::cause(full())),
        ] {
            let before = error.to_string();
            let after = error.or_filled();
            assert!(matches!(after, Error::Filled(_)), "{before}: {after}");
        }
        for error in [
            file("write", path)(io::ErrorKind::PermissionDenied.into()),
            copy(of_sqlite(ffi::SQLITE_BUSY)),
        ] {
            let after = error.or_filled();
            assert!(!matches!(after, Error::Filled(_)), "{after}");
        }
    }
}
