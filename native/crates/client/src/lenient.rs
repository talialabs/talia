//! How an answer is read that may say less, or something else, than this client knows.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// The rows of a list. One that cannot be read is left out alone: it must not cost the rows
/// around it. Null reads as none.
pub(crate) fn rows<'de, D, T>(from: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let rows: Vec<Value> = or_default(from)?;
    let read = rows.into_iter().filter_map(|row| T::deserialize(row).ok());
    Ok(read.collect())
}

/// The server may write `null` for a member it may also leave out (`Schema.optional`).
pub(crate) fn or_default<'de, D, T>(from: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(from)?.unwrap_or_default())
}
