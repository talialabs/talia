//! Helpers the generated code calls, here and in `talia-contracts-rpc`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// A key that can be absent, null or a value, where absent and null differ.
///
/// `None` is an absent key, `Some(None)` is null. Use with
/// `#[serde(default, skip_serializing_if = "Option::is_none")]`.
pub mod double_option {
    use super::{Deserialize, Deserializer, Serialize, Serializer};

    /// Writes the inner option; the absent case is skipped by the field attribute.
    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    /// Reads a present key: null becomes `Some(None)`.
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(deserializer).map(Some)
    }
}

/// The string value of `tag` in a JSON object, used to pick a union member.
#[doc(hidden)]
pub fn tag_of<'a>(value: &'a Value, tag: &str) -> Option<&'a str> {
    value.get(tag).and_then(Value::as_str)
}

/// Decodes one union member from the value the union was read into.
#[doc(hidden)]
pub fn member<T: DeserializeOwned, E: serde::de::Error>(value: &Value) -> Result<T, E> {
    T::deserialize(value).map_err(E::custom)
}

#[doc(hidden)]
pub fn unknown_tag<E: serde::de::Error>(union: &str, tag: &str, found: Option<&str>) -> E {
    match found {
        Some(found) => E::custom(format_args!("{union}: unknown {tag} `{found}`")),
        None => missing_tag(union, tag),
    }
}

#[doc(hidden)]
pub fn missing_tag<E: serde::de::Error>(union: &str, tag: &str) -> E {
    E::custom(format_args!(
        "{union}: expected an object with a string `{tag}`"
    ))
}

/// Decodes the value upstream's decoder produces for an absent key.
///
/// `json` is a constant the exporter read from upstream, so decoding it cannot
/// fail for a type generated from the same schema; a test evaluates every one.
#[doc(hidden)]
pub fn decoding_default<T: DeserializeOwned>(field: &str, json: &str) -> T {
    match serde_json::from_str(json) {
        Ok(value) => value,
        Err(error) => panic!("decoding default of {field} does not decode: {error}"),
    }
}

/// An error for a literal that has the wrong value.
#[doc(hidden)]
pub fn wrong_literal<E: serde::de::Error>(expected: &dyn std::fmt::Display) -> E {
    E::custom(format_args!("expected the literal {expected}"))
}
