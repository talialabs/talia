//! Typed rows and JSON columns.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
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

/// A column holding JSON text, read into `T`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Json<T>(pub T);

impl<T: DeserializeOwned> FromSql for Json<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        match serde_json::from_str(text) {
            Ok(value) => Ok(Json(value)),
            // JavaScript writes a lone surrogate as an escape that no Rust
            // string can hold; read it as U+FFFD, as SQLite's readers in
            // Node do with its bytes.
            Err(error) => match without_lone_surrogates(text) {
                Some(cleaned) => serde_json::from_str(&cleaned)
                    .map(Json)
                    .map_err(|error| FromSqlError::Other(Box::new(error))),
                None => Err(FromSqlError::Other(Box::new(error))),
            },
        }
    }
}

/// The text with each unpaired surrogate escape replaced, or `None` when it
/// has none.
fn without_lone_surrogates(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let unit = |at: usize| -> Option<u32> {
        if bytes.get(at..at + 2)? != b"\\u" {
            return None;
        }
        u32::from_str_radix(text.get(at + 2..at + 6)?, 16).ok()
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        match unit(at) {
            Some(0xd800..=0xdbff) if matches!(unit(at + 6), Some(0xdc00..=0xdfff)) => at += 12,
            Some(0xd800..=0xdfff) => {
                out.push_str(&text[copied..at]);
                out.push_str("\\ufffd");
                at += 6;
                copied = at;
            }
            // Any other escape; skipping both bytes keeps `\\u` apart from `\u`.
            _ => at += 2,
        }
    }
    (copied > 0).then(|| out + &text[copied..])
}

/// Writes a JSON value as text. talia writes JSON as `JSON.stringify` does;
/// the crate that does that is passed in here.
pub type JsonWriter = fn(&serde_json::Value) -> String;

/// The text to store in a JSON column.
pub fn json_text<T: Serialize + ?Sized>(
    writer: JsonWriter,
    value: &T,
) -> serde_json::Result<String> {
    Ok(writer(&serde_json::to_value(value)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json_with_lone_surrogates() {
        let read = |text: &str| {
            Json::<String>::column_result(ValueRef::Text(text.as_bytes())).map(|json| json.0)
        };
        assert_eq!(read(r#""a\ud800b""#).unwrap(), "a\u{fffd}b");
        assert_eq!(read(r#""\udc00\ud83d\ude00""#).unwrap(), "\u{fffd}😀");
        assert_eq!(read(r#""\\ud800""#).unwrap(), "\\ud800");
        assert!(read("\"a").is_err());
    }
}
