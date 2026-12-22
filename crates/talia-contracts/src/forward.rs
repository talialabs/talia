//! Upstream's forward-compatible schemas (`baseSchemas.ts`): an older reader
//! drops what a newer writer added, where a strict one would fail the whole
//! message.
//!
//! | Upstream | Here |
//! |---|---|
//! | `ForwardCompatibleArray` | [`LenientVec`] |
//! | `ForwardCompatibleUnionArray` | [`known_elements`] |
//! | `ForwardCompatibleUnion` | an `Unknown(`[`UnknownUnionMember`]`)` variant |
//! | `ForwardCompatibleOptional`, `OmittedWhenNull` | [`lenient_option`] |
//! | `ForwardCompatibleNullable`, on a key that may be absent | [`lenient_double_option`] |

use serde::de::{DeserializeOwned, Error as _};
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// A value of `T`, or `None` when the JSON is not one.
fn readable<T: DeserializeOwned>(value: Value) -> Option<T> {
    T::deserialize(value).ok()
}

/// An array that leaves out, on reading, the elements that are not a `T`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LenientVec<T>(pub Vec<T>);

impl<T> Default for LenientVec<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> std::ops::Deref for LenientVec<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T> std::ops::DerefMut for LenientVec<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.0
    }
}

impl<T> From<Vec<T>> for LenientVec<T> {
    fn from(elements: Vec<T>) -> Self {
        Self(elements)
    }
}

impl<T> FromIterator<T> for LenientVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(elements: I) -> Self {
        Self(elements.into_iter().collect())
    }
}

impl<T> IntoIterator for LenientVec<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<T: Serialize> Serialize for LenientVec<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for LenientVec<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let elements = Vec::<Value>::deserialize(deserializer)?;
        Ok(elements.into_iter().filter_map(readable).collect())
    }
}

/// Reads an array of tagged members, leaving out those whose tag, found by
/// following `path`, is a string not among `known`. Every other element must
/// be a `T`: a damaged member of a known kind is an error.
///
/// # Errors
///
/// When the value is no array or an element that stays is not a `T`.
pub fn known_elements<'de, T: DeserializeOwned, D: Deserializer<'de>>(
    deserializer: D,
    path: &[&str],
    known: &[&str],
) -> Result<Vec<T>, D::Error> {
    let is_newer = |element: &Value| {
        path.iter()
            .try_fold(element, |value, key| value.get(key))
            .and_then(Value::as_str)
            .is_some_and(|tag| !known.contains(&tag))
    };
    Vec::<Value>::deserialize(deserializer)?
        .into_iter()
        .filter(|element| !is_newer(element))
        .map(|element| T::deserialize(element).map_err(D::Error::custom))
        .collect()
}

/// A union member of a kind this build does not know. It is read and never
/// written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownUnionMember {
    /// The key that tells members apart.
    pub tag: &'static str,
    /// What the key held.
    pub value: String,
}

impl UnknownUnionMember {
    #[must_use]
    pub fn new(tag: &'static str, value: &str) -> Self {
        Self {
            tag,
            value: value.to_owned(),
        }
    }
}

impl Serialize for UnknownUnionMember {
    fn serialize<S: Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
        Err(S::Error::custom(format_args!(
            "Unknown {} values are never sent.",
            self.tag
        )))
    }
}

/// `deserialize_with` for a field that reads as absent when its value is not a
/// `T`.
///
/// # Errors
///
/// Only when the input is not JSON.
pub fn lenient_option<'de, T: DeserializeOwned, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Value::deserialize(deserializer).map(readable)
}

/// The same for a key that may hold `null`, which stays apart from no key.
pub mod lenient_double_option {
    use super::{DeserializeOwned, Deserializer, Serialize, Serializer, Value};
    use serde::Deserialize;

    /// # Errors
    ///
    /// When the value fails to serialize.
    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        crate::serde_util::double_option::serialize(value, serializer)
    }

    /// # Errors
    ///
    /// Only when the input is not JSON.
    pub fn deserialize<'de, T: DeserializeOwned, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Null => Some(None),
            value => super::readable(value).map(Some),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn lenient_vec_drops_what_it_cannot_read() {
        let read: LenientVec<u8> = serde_json::from_value(json!([1, "two", 3, 999, null])).unwrap();
        assert_eq!(read.0, vec![1, 3]);
        assert_eq!(serde_json::to_value(&read).unwrap(), json!([1, 3]));
    }

    #[test]
    fn unknown_members_are_never_sent() {
        let member = UnknownUnionMember::new("type", "new-kind");
        let error = serde_json::to_string(&member).unwrap_err().to_string();
        assert_eq!(error, "Unknown type values are never sent.");
    }
}
