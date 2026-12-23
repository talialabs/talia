//! JSON as upstream reads and writes it: with JavaScript's `JSON.parse` and
//! `JSON.stringify`.
//!
//! Writing takes any [`Serialize`] value and gives, byte for byte, what
//! `JSON.stringify` gives for the object upstream would hold: numbers as
//! `Number::toString` writes them, an integer beyond 2^53 as the nearest
//! double, lone surrogates as escapes (see [`utf16`]), and each object's
//! array-index keys first, the others in the order given. It writes straight
//! into the output, with no intermediate [`Value`].
//!
//! `undefined` has no counterpart: skip an absent property with
//! `#[serde(skip_serializing_if = "Option::is_none")]`, or it is written
//! `null`.

mod digest;
mod lenient;
mod number;
mod object;
mod parse;
mod scan;
mod ser;
pub mod utf16;

use std::io;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use digest::{canonical_digest, canonical_json};
pub use lenient::{parse_lenient, strip_lenient};
pub use number::number_to_string;
pub use object::first_object;
pub use parse::{MAX_DEPTH, SyntaxError, parse};
pub use ser::array_index;

/// Why [`from_str`] failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The text is not JSON: what `JSON.parse` would throw.
    #[error(transparent)]
    Syntax(#[from] SyntaxError),
    /// The JSON does not fit the type.
    #[error(transparent)]
    Data(#[from] serde_json::Error),
}

fn append_with<T: Serialize + ?Sized>(
    out: &mut Vec<u8>,
    value: &T,
    pretty: bool,
) -> Result<(), serde_json::Error> {
    value.serialize(&mut ser::Writer {
        out,
        pretty,
        depth: 0,
        limit: usize::MAX,
    })
}

/// Appends `JSON.stringify(value)` to `out`, for a caller that reuses its
/// buffer.
///
/// # Errors
///
/// When a map's key is not a string or number, or a `Serialize` impl fails.
/// `out` then ends in a part of the value.
pub fn append<T: Serialize + ?Sized>(
    out: &mut Vec<u8>,
    value: &T,
) -> Result<(), serde_json::Error> {
    append_with(out, value, false)
}

/// `JSON.stringify(value)` as bytes.
///
/// # Errors
///
/// As [`append`].
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut out = Vec::with_capacity(128);
    append_with(&mut out, value, false)?;
    Ok(out)
}

/// `JSON.stringify(value, null, 2)` as bytes.
///
/// # Errors
///
/// As [`append`].
pub fn to_vec_pretty<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut out = Vec::with_capacity(128);
    append_with(&mut out, value, true)?;
    Ok(out)
}

/// `JSON.stringify(value, null, 2)` that stops soon after `limit` bytes, for a
/// value whose indented form could be far larger than itself. `Err` holds what
/// was written by then.
///
/// # Errors
///
/// When the text grew past `limit`, or `value` cannot be written.
pub fn to_string_pretty_within<T: Serialize + ?Sized>(
    value: &T,
    limit: usize,
) -> Result<String, String> {
    let mut out = Vec::with_capacity(128);
    let written = value.serialize(&mut ser::Writer {
        out: &mut out,
        pretty: true,
        depth: 0,
        limit,
    });
    let text = String::from_utf8_lossy(&out).into_owned();
    match written {
        Ok(()) if text.len() <= limit => Ok(text),
        _ => Err(text),
    }
}

fn into_string(out: Vec<u8>) -> Result<String, serde_json::Error> {
    String::from_utf8(out)
        .map_err(|error| serde_json::Error::io(io::Error::new(io::ErrorKind::InvalidData, error)))
}

/// `JSON.stringify(value)`.
///
/// # Errors
///
/// As [`append`].
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String, serde_json::Error> {
    to_vec(value).and_then(into_string)
}

/// `JSON.stringify(value, null, 2)`.
///
/// # Errors
///
/// As [`append`].
pub fn to_string_pretty<T: Serialize + ?Sized>(value: &T) -> Result<String, serde_json::Error> {
    to_vec_pretty(value).and_then(into_string)
}

/// [`to_vec`] into a writer.
///
/// # Errors
///
/// As [`append`], and when the writer fails.
pub fn to_writer<W: io::Write, T: Serialize + ?Sized>(
    mut writer: W,
    value: &T,
) -> Result<(), serde_json::Error> {
    writer
        .write_all(&to_vec(value)?)
        .map_err(serde_json::Error::io)
}

/// `JSON.stringify(value)` of a [`Value`], which cannot fail.
#[must_use]
pub fn stringify(value: &Value) -> String {
    to_string(value).unwrap_or_default()
}

/// `JSON.stringify(value, null, 2)` of a [`Value`].
#[must_use]
pub fn stringify_pretty(value: &Value) -> String {
    to_string_pretty(value).unwrap_or_default()
}

/// `JSON.parse(text)` into a type.
///
/// serde_json reads it directly when it can. Where the two differ (a lone
/// surrogate, a duplicate field, a whole number written `1.0`, a number beyond
/// a double, deep nesting) the text is read again with [`parse`], so the
/// result is JavaScript's. A [`Value`] is better read with [`parse`], which
/// also normalizes numbers and key order.
///
/// # Errors
///
/// When the text is not JSON or does not fit `T`.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, Error> {
    match serde_json::from_str(text) {
        Ok(value) => Ok(value),
        Err(_) => Ok(serde_json::from_value(parse(text)?)?),
    }
}

/// [`from_str`] of UTF-8 bytes, invalid sequences read as U+FFFD as Node
/// decodes them.
///
/// # Errors
///
/// As [`from_str`].
pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    match serde_json::from_slice(bytes) {
        Ok(value) => Ok(value),
        Err(_) => from_str(&String::from_utf8_lossy(bytes)),
    }
}
