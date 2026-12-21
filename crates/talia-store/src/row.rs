//! Typed rows and JSON columns.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, Params, Row};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::Result;

/// A type read from one row of a query.
pub trait FromRow: Sized {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self>;
}

/// Typed queries on a connection, and so on a [`crate::WriteTx`] too.
/// Statements are prepared once and kept.
pub trait Query {
    /// Every row.
    fn all<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Vec<T>>;

    /// The first row, if there is one.
    fn first<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Option<T>>;

    /// Runs a statement and returns how many rows it changed.
    fn run(&self, sql: &str, params: impl Params) -> Result<usize>;
}

impl Query for Connection {
    fn all<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Vec<T>> {
        let mut statement = self.prepare_cached(sql)?;
        let rows = statement.query_map(params, |row| T::from_row(row))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn first<T: FromRow>(&self, sql: &str, params: impl Params) -> Result<Option<T>> {
        let mut statement = self.prepare_cached(sql)?;
        let mut rows = statement.query(params)?;
        Ok(rows.next()?.map(T::from_row).transpose()?)
    }

    fn run(&self, sql: &str, params: impl Params) -> Result<usize> {
        Ok(self.prepare_cached(sql)?.execute(params)?)
    }
}

/// A column holding JSON text, read and written as JavaScript's `JSON.parse`
/// and `JSON.stringify` do.
///
/// A string of it may hold talia-json's stand-ins for lone surrogates. Pass
/// such a string through `talia_json::utf16::to_well_formed` before binding it
/// to a text column by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Json<T>(pub T);

impl<T: DeserializeOwned> FromSql for Json<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        talia_json::from_str(value.as_str()?)
            .map(Json)
            .map_err(|error| FromSqlError::Other(Box::new(error)))
    }
}

impl<T: Serialize> ToSql for Json<T> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        talia_json::to_string(&self.0)
            .map(ToSqlOutput::from)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_column_keeps_lone_surrogates() {
        let conn = Connection::open_in_memory().unwrap();
        let text = r#"["a\ud800b",1]"#;
        let read: Json<serde_json::Value> = conn
            .query_row("SELECT ?1", [text], |row| row.get(0))
            .unwrap();
        let written: String = conn
            .query_row("SELECT ?1", [read], |row| row.get(0))
            .unwrap();
        assert_eq!(written, text);
    }
}
