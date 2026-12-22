//! Small helpers for JSON values, with the meaning JavaScript gives them.

use serde_json::{Map, Value};
use talia_prims::js::{slice, trim, utf16_len};

pub type Object = Map<String, Value>;

#[macro_export]
macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: std::sync::LazyLock<$crate::js::Regex> = std::sync::LazyLock::new(|| {
            $crate::js::Regex::new($pattern).expect("a constant pattern")
        });
    };
}
pub use crate::regex;
pub use ::regex::Regex;

/// The object `value` is, if it is one.
#[must_use]
pub fn object(value: Option<&Value>) -> Option<&Object> {
    value.and_then(Value::as_object)
}

#[must_use]
pub fn text<'a>(record: &'a Object, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

/// `value.trim()` when something is left of it.
#[must_use]
pub fn trimmed(value: Option<&Value>) -> Option<&str> {
    filled(value.and_then(Value::as_str)?)
}

/// `text.trim()` when something is left of it.
#[must_use]
pub fn filled(text: &str) -> Option<&str> {
    Some(trim(text)).filter(|text| !text.is_empty())
}

/// `value !== undefined && value !== null`.
#[must_use]
pub fn present<'a>(record: &'a Object, key: &str) -> Option<&'a Value> {
    record.get(key).filter(|value| !value.is_null())
}

/// `text.slice(0, end)`.
#[must_use]
pub fn head(text: &str, end: usize) -> String {
    slice(text, 0, Some(i64::try_from(end).unwrap_or(i64::MAX))).into_owned()
}

/// The last `count` UTF-16 units.
#[must_use]
pub fn tail(text: &str, count: usize) -> String {
    let start = utf16_len(text).saturating_sub(count);
    slice(text, i64::try_from(start).unwrap_or(i64::MAX), None).into_owned()
}

/// Sets `key` when there is a value: the `...(x ? { key: x } : {})` of upstream.
pub fn put(record: &mut Object, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        record.insert(key.to_owned(), value.into());
    }
}

/// `{ ...left, ...right }`.
#[must_use]
pub fn spread(left: Option<&Object>, right: &Object) -> Object {
    let mut merged = left.cloned().unwrap_or_default();
    for (key, value) in right {
        merged.insert(key.clone(), value.clone());
    }
    merged
}
