//! Building a query whose clauses depend on a filter, and reading its rows.

use serde::Serialize;
use serde::de::DeserializeOwned;
use talia_json::utf16::to_well_formed;
use talia_store::rusqlite::types::{FromSql, Value};
use talia_store::rusqlite::{Connection, params_from_iter};
use talia_store::{FromRow, Json, Query, rusqlite};

use crate::error::Failure;

/// SQL text and the values of its `?` placeholders, in order.
#[derive(Default)]
pub(crate) struct Sql {
    text: String,
    params: Vec<Value>,
}

impl Sql {
    pub(crate) fn new(text: &str) -> Self {
        let mut sql = Self::default();
        sql.push(text);
        sql
    }

    pub(crate) fn push(&mut self, text: &str) -> &mut Self {
        self.text.push_str(text);
        self.text.push(' ');
        self
    }

    /// A placeholder holding `value`, bound as Node binds a string.
    pub(crate) fn bind(&mut self, value: &str) -> &mut Self {
        self.value(Value::Text(to_well_formed(value).into_owned()))
    }

    pub(crate) fn bind_optional(&mut self, value: Option<&str>) -> &mut Self {
        match value {
            Some(value) => self.bind(value),
            None => self.value(Value::Null),
        }
    }

    pub(crate) fn integer(&mut self, value: u64) -> &mut Self {
        // Stored numbers are JavaScript's, which SQLite holds exactly as `i64`.
        self.value(Value::Integer(i64::try_from(value).unwrap_or(i64::MAX)))
    }

    fn value(&mut self, value: Value) -> &mut Self {
        self.text.push_str("? ");
        self.params.push(value);
        self
    }

    /// A placeholder holding `values` as the JSON array `json_each` reads.
    pub(crate) fn bind_list<T: Serialize>(&mut self, values: &[T]) -> Result<&mut Self, Failure> {
        let list = talia_json::to_string(&values)?;
        Ok(self.value(Value::Text(list)))
    }

    /// `(SELECT value FROM json_each(?))`, the right side of an `IN`.
    pub(crate) fn each<T: Serialize>(&mut self, values: &[T]) -> Result<&mut Self, Failure> {
        self.push("(SELECT value FROM json_each(");
        self.bind_list(values)?;
        Ok(self.push("))"))
    }

    /// Every row's record, stored as JSON in its first column.
    pub(crate) fn payloads<T: DeserializeOwned>(
        &self,
        conn: &Connection,
    ) -> Result<Vec<T>, Failure> {
        Ok(self
            .rows::<Payload<T>>(conn)?
            .into_iter()
            .map(|row| row.0)
            .collect())
    }

    pub(crate) fn rows<T: FromRow>(&self, conn: &Connection) -> Result<Vec<T>, Failure> {
        Ok(conn.all(&self.text, params_from_iter(self.params.iter()))?)
    }

    /// The first column of every row.
    pub(crate) fn column<T: FromSql>(&self, conn: &Connection) -> Result<Vec<T>, Failure> {
        Ok(self
            .rows::<First<T>>(conn)?
            .into_iter()
            .map(|row| row.0)
            .collect())
    }
}

pub(crate) struct Payload<T>(pub(crate) T);

impl<T: DeserializeOwned> FromRow for Payload<T> {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get::<_, Json<T>>(0)?.0))
    }
}

struct First<T>(T);

impl<T: FromSql> FromRow for First<T> {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self(row.get(0)?))
    }
}
