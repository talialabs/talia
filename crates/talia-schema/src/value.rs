//! A JavaScript value, as far as the schemas need one. JSON cannot say
//! `undefined`, and the schemas tell an instance of a class from a plain object.

use indexmap::IndexMap;
use serde_json::{Map as JsonMap, Number, Value as Json};

use crate::{base64, date, js};

/// An object's properties, in the order `Object.keys` lists them.
pub(crate) type Map = IndexMap<String, Value>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object(Map),
    /// A `DateTime.Utc`, in milliseconds since the epoch.
    DateTime(f64),
    /// A `Duration`, in milliseconds.
    Duration(f64),
    /// An `Option`.
    Option(Option<Box<Value>>),
    Redacted(Box<Value>),
    /// A `Uint8Array`.
    Bytes(Vec<u8>),
    /// An `Error`: `name`, `message` and perhaps `cause`.
    Error(Box<Map>),
    /// A member of a forward compatible union that upstream does not know.
    UnknownMember(Box<(String, Value)>),
}

/// The largest integer a `number` holds exactly.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

impl Value {
    /// The value `JSON.parse` would have made.
    pub(crate) fn from_json(json: &Json) -> Self {
        match json {
            Json::Null => Self::Null,
            Json::Bool(flag) => Self::Bool(*flag),
            Json::Number(number) => Self::Number(number.as_f64().unwrap_or(f64::NAN)),
            Json::String(text) => Self::String(text.clone()),
            Json::Array(items) => Self::Array(items.iter().map(Self::from_json).collect()),
            Json::Object(entries) => Self::object(
                entries
                    .iter()
                    .map(|(key, entry)| (key.clone(), Self::from_json(entry)))
                    .collect(),
            ),
        }
    }

    /// An object with its keys in JavaScript's order.
    pub(crate) fn object(mut entries: Map) -> Self {
        order_keys(&mut entries);
        Self::Object(entries)
    }

    pub(crate) fn text(text: &str) -> Self {
        Self::String(text.to_owned())
    }

    /// The value `JSON.parse(JSON.stringify(value))` would give; `undefined` at
    /// the top becomes `null`.
    pub(crate) fn to_json(&self) -> Json {
        self.write_json(false)
    }

    /// The form talia's callers see: [`to_json`](Self::to_json), except that a
    /// non-finite number keeps its wire text rather than turning into `null`.
    pub(crate) fn to_plain_json(&self) -> Json {
        self.write_json(true)
    }

    fn write_json(&self, keep_non_finite: bool) -> Json {
        match self {
            Self::Undefined | Self::Null => Json::Null,
            Self::Bool(flag) => Json::Bool(*flag),
            Self::Number(number) if keep_non_finite && !number.is_finite() => {
                Json::String(js::number_to_string(*number))
            }
            Self::Number(number) => number_to_json(*number),
            Self::String(text) => Json::String(text.clone()),
            Self::Array(items) => Json::Array(
                items
                    .iter()
                    .map(|item| item.write_json(keep_non_finite))
                    .collect(),
            ),
            Self::Object(entries) => Json::Object(
                entries
                    .iter()
                    .filter(|(_, entry)| !matches!(entry, Self::Undefined))
                    .map(|(key, entry)| (key.clone(), entry.write_json(keep_non_finite)))
                    .collect::<JsonMap<_, _>>(),
            ),
            other => other.to_plain().write_json(keep_non_finite),
        }
    }

    /// An instance written as the plain value talia's callers see.
    pub(crate) fn to_plain(&self) -> Self {
        match self {
            Self::DateTime(millis) => Self::String(date::to_iso_string(*millis)),
            Self::Duration(millis) => Self::Number(*millis),
            Self::Option(option) => {
                let mut entries = Map::new();
                match option {
                    Some(value) => {
                        entries.insert("_tag".to_owned(), Self::text("Some"));
                        entries.insert("value".to_owned(), (**value).clone());
                    }
                    None => {
                        entries.insert("_tag".to_owned(), Self::text("None"));
                    }
                }
                Self::Object(entries)
            }
            Self::Redacted(value) => (**value).clone(),
            Self::Bytes(bytes) => Self::String(base64::encode(bytes)),
            Self::Error(entries) => Self::Object((**entries).clone()),
            Self::UnknownMember(member) => {
                Self::Object([(member.0.clone(), member.1.clone())].into_iter().collect())
            }
            plain => plain.clone(),
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn as_object(&self) -> Option<&Map> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// `value[key]`, `undefined` when there is no such property.
    pub(crate) fn get(&self, key: &str) -> &Self {
        static UNDEFINED: Value = Value::Undefined;
        self.as_object()
            .and_then(|entries| entries.get(key))
            .unwrap_or(&UNDEFINED)
    }

    /// `value !== undefined`.
    pub(crate) fn is_defined(&self) -> bool {
        !matches!(self, Self::Undefined)
    }

    /// The number, or `NaN`, which fails every comparison.
    pub(crate) fn number(&self) -> f64 {
        match self {
            Self::Number(number) => *number,
            _ => f64::NAN,
        }
    }

    /// Whether the value is true in a condition.
    pub(crate) fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(flag) => *flag,
            Self::Number(number) => *number != 0.0 && !number.is_nan(),
            Self::String(text) => !text.is_empty(),
            _ => true,
        }
    }
}

fn number_to_json(number: f64) -> Json {
    if number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER {
        // Includes -0, which `JSON.stringify` writes as 0.
        Json::Number(Number::from(number as i64))
    } else {
        Number::from_f64(number).map_or(Json::Null, Json::Number)
    }
}

/// Whether `key` is an array index, which objects list before other keys.
fn array_index(key: &str) -> Option<u32> {
    let canonical = key == "0" || !key.starts_with('0');
    if !canonical || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse::<u32>().ok().filter(|&index| index < u32::MAX)
}

/// Puts array index keys first, in numeric order.
pub(crate) fn order_keys(entries: &mut Map) {
    if entries.keys().any(|key| array_index(key).is_some()) {
        entries.sort_by_cached_key(|key, _| match array_index(key) {
            Some(index) => (0, index),
            // The sort is stable, so the others keep their order.
            None => (1, 0),
        });
    }
}
