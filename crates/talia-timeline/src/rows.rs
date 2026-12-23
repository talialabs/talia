//! Reading `payload_json` columns.

use serde::de::DeserializeOwned;
use talia_store::rusqlite::types::Value;
use talia_store::rusqlite::{CachedStatement, Connection, Params};
use talia_store::{Json, rusqlite};

use crate::error::Result;
use crate::item::Item;

/// The first column of every row.
pub fn column<T: rusqlite::types::FromSql>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Vec<T>> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement.query_map(params, |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Binds the parameters a statement names and leaves out the others, so that
/// statements built from shared SQL take one list of values.
pub(crate) fn bound<'conn>(
    conn: &'conn Connection,
    sql: &str,
    params: &[(&str, Value)],
) -> Result<CachedStatement<'conn>> {
    let mut statement = conn.prepare_cached(sql)?;
    for (name, value) in params {
        if let Some(index) = statement.parameter_index(name)? {
            statement.raw_bind_parameter(index, value)?;
        }
    }
    Ok(statement)
}

/// [`column`] with named parameters.
pub fn named<T: rusqlite::types::FromSql>(
    conn: &Connection,
    sql: &str,
    params: &[(&str, Value)],
) -> Result<Vec<T>> {
    let mut statement = bound(conn, sql, params)?;
    let mut rows = statement.raw_query();
    let mut values = Vec::new();
    while let Some(row) = rows.next()? {
        values.push(row.get(0)?);
    }
    Ok(values)
}

/// [`all`] with named parameters.
pub fn named_all<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: &[(&str, Value)],
) -> Result<Vec<T>> {
    Ok(named::<Json<T>>(conn, sql, params)?
        .into_iter()
        .map(|Json(value)| value)
        .collect())
}

pub fn named_items(conn: &Connection, sql: &str, params: &[(&str, Value)]) -> Result<Vec<Item>> {
    Ok(named_all(conn, sql, params)?
        .into_iter()
        .map(Item::new)
        .collect())
}

/// A stored value as a record field, refused as upstream's decoder refuses it.
pub fn id<T>(value: String) -> Result<T>
where
    T: TryFrom<String>,
    T::Error: std::fmt::Display,
{
    T::try_from(value).map_err(crate::error::invalid)
}

/// `JSON.stringify` of a list of ids, to bind for `json_each`.
pub fn id_list<'a>(ids: impl IntoIterator<Item = &'a str>) -> String {
    talia_json::stringify(&ids.into_iter().collect::<Vec<_>>().into())
}
