//! What the generated `Serialize` and `Deserialize` code calls, here and in
//! `talia-contracts-rpc`. It is public for that code and for the [`literal!`]
//! types.
//!
//! [`literal!`]: crate::literal

use std::fmt;

use serde::de::{DeserializeOwned, Error, Unexpected, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::Number;

/// `with` for a key that is absent (`None`), `null` (`Some(None)`) or holds a
/// value. Leaving out the absent key is the field's `skip_serializing_if`.
pub mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// # Errors
    ///
    /// When the value fails to serialize.
    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(Some(value)) => value.serialize(serializer),
            Some(None) | None => serializer.serialize_none(),
        }
    }

    /// Runs only for a key that is there.
    ///
    /// # Errors
    ///
    /// When the value is neither `null` nor a `T`.
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::deserialize(deserializer).map(Some)
    }
}

/// The string under `tag`, which chooses a union's member.
#[must_use]
pub fn tag_of<'a>(value: &'a Value, tag: &str) -> Option<&'a str> {
    value.get(tag)?.as_str()
}

/// Reads one member of a union from the object read so far.
///
/// # Errors
///
/// When the object is not a `T`.
pub fn member<T: DeserializeOwned, E: Error>(value: &Value) -> Result<T, E> {
    T::deserialize(value).map_err(E::custom)
}

/// No member of `union` has this tag.
pub fn unknown_tag<E: Error>(union: &str, tag: &str, found: Option<&str>) -> E {
    match found {
        Some(found) => E::custom(format_args!("{union} has no member with {tag} {found:?}")),
        None => missing_tag(union, tag),
    }
}

/// The object has no string under the tag.
pub fn missing_tag<E: Error>(union: &str, tag: &str) -> E {
    E::custom(format_args!("{union} needs a string {tag}"))
}

/// The value upstream's decoder gives `field` when its key is absent, written
/// by the exporter as JSON.
///
/// # Panics
///
/// When the generated JSON does not fit the field. The test
/// `every_decoding_default_decodes` reads each one.
#[must_use]
pub fn decoding_default<T: DeserializeOwned>(field: &str, json: &str) -> T {
    serde_json::from_str(json).unwrap_or_else(|error| {
        panic!("the decoding default of {field} does not fit its type: {error}")
    })
}

/// The value was not the literal the field is fixed to.
pub fn wrong_literal<E: Error>(expected: &dyn fmt::Display) -> E {
    E::custom(format_args!("expected {expected}"))
}

// The literal types share these, so that each of them does not compile its own
// reader.

struct StrLiteral(&'static str);

impl Visitor<'_> for StrLiteral {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}", self.0)
    }

    fn visit_str<E: Error>(self, found: &str) -> Result<(), E> {
        if found == self.0 {
            Ok(())
        } else {
            Err(E::invalid_value(Unexpected::Str(found), &self))
        }
    }
}

#[doc(hidden)]
pub fn str_literal<'de, D: Deserializer<'de>>(
    deserializer: D,
    expected: &'static str,
) -> Result<(), D::Error> {
    deserializer.deserialize_str(StrLiteral(expected))
}

#[doc(hidden)]
pub fn bool_literal<'de, D: Deserializer<'de>>(
    deserializer: D,
    expected: bool,
) -> Result<(), D::Error> {
    if bool::deserialize(deserializer)? == expected {
        Ok(())
    } else {
        Err(wrong_literal(&expected))
    }
}

#[doc(hidden)]
#[allow(clippy::float_cmp)]
pub fn number_literal<'de, D: Deserializer<'de>>(
    deserializer: D,
    expected: f64,
) -> Result<(), D::Error> {
    if Number::deserialize(deserializer)?.get() == expected {
        Ok(())
    } else {
        Err(wrong_literal(&Number::new(expected)))
    }
}
