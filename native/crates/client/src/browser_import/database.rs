//! The database a browser keeps its cookies in, opened to be read and never to be changed.

use std::path::Path;
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Row};

use super::Reason;

/// Any failure: what SQLite says of one can name the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Failed;

impl From<rusqlite::Error> for Failed {
    fn from(_: rusqlite::Error) -> Self {
        Self
    }
}

impl From<Failed> for Reason {
    fn from(_: Failed) -> Self {
        Self::ReadFailed
    }
}

/// Opens a file for one reading. All that is asked of it is of one moment, whatever a browser that is
/// started meanwhile writes.
pub(super) fn open(file: &Path) -> Result<Connection, Failed> {
    // SQLite would read more into a name that begins with "file:". A whole path never does.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let database = Connection::open_with_flags(file, flags)?;
    // One that is locked is not waited for, as upstream does not.
    database.busy_timeout(Duration::ZERO)?;
    database.execute_batch("begin")?;
    Ok(database)
}

/// An empty one: a Chromium cuts a broken jar down to a file without tables.
pub(super) fn has_table(database: &Connection, name: &str) -> Result<bool, Failed> {
    let mut tables =
        database.prepare("select 1 from sqlite_master where type = 'table' and name = ?1")?;
    Ok(tables.exists([name])?)
}

/// Every row, or a failure when one of them is not as it should be: upstream decodes all of them
/// before it looks at the first.
pub(super) fn rows<T>(
    database: &Connection,
    query: &str,
    mut read: impl FnMut(&Row<'_>) -> Result<T, Failed>,
) -> Result<Vec<T>, Failed> {
    let mut query = database.prepare(query)?;
    let mut rows = query.query([])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(read(row)?);
    }
    Ok(all)
}

/// `Schema.String`.
pub(super) fn text(row: &Row<'_>, column: &str) -> Result<String, Failed> {
    text_or_null(row, column)?.ok_or(Failed)
}

/// `Schema.NullOr(Schema.String)`.
pub(super) fn text_or_null(row: &Row<'_>, column: &str) -> Result<Option<String>, Failed> {
    match row.get_ref(column)? {
        ValueRef::Null => Ok(None),
        ValueRef::Text(text) => Ok(Some(String::from_utf8_lossy(text).into_owned())),
        _ => Err(Failed),
    }
}

/// `Schema.Uint8Array`.
pub(super) fn bytes(row: &Row<'_>, column: &str) -> Result<Vec<u8>, Failed> {
    match row.get_ref(column)? {
        ValueRef::Blob(bytes) => Ok(bytes.to_vec()),
        _ => Err(Failed),
    }
}

/// `Schema.Number`.
pub(super) fn number(row: &Row<'_>, column: &str) -> Result<f64, Failed> {
    number_or_null(row, column)?.ok_or(Failed)
}

/// `Schema.NullOr(Schema.Number)`. As in Node one beyond JavaScript's whole numbers is a failure.
pub(super) fn number_or_null(row: &Row<'_>, column: &str) -> Result<Option<f64>, Failed> {
    const SAFE: i64 = (1 << 53) - 1;
    match row.get_ref(column)? {
        ValueRef::Null => Ok(None),
        ValueRef::Real(number) => Ok(Some(number)),
        #[expect(clippy::cast_precision_loss, reason = "looked at in the guard")]
        ValueRef::Integer(number) if (-SAFE..=SAFE).contains(&number) => Ok(Some(number as f64)),
        _ => Err(Failed),
    }
}
