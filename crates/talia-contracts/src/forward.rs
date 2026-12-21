//! Upstream's forward-compatible helpers, `packages/contracts/src/baseSchemas.ts`
//! lines 106 to 300 at the pinned commit.
//!
//! They let an older peer read data from a newer one: a value it cannot decode
//! is dropped instead of failing the whole message.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// A `ForwardCompatibleArray(T)`: elements that do not decode are left out.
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
    fn from(value: Vec<T>) -> Self {
        Self(value)
    }
}

impl<T> FromIterator<T> for LenientVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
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
        Ok(Self(
            elements
                .iter()
                .filter_map(|element| T::deserialize(element).ok())
                .collect(),
        ))
    }
}

/// Reads an array upstream filters after decoding
/// (`ForwardCompatibleUnionArray`): an element whose string at `path` is none of
/// `tags` is left out, and any other element has to decode.
#[doc(hidden)]
pub fn known_elements<'de, T: DeserializeOwned, D: Deserializer<'de>>(
    deserializer: D,
    path: &[&str],
    tags: &[&str],
) -> Result<Vec<T>, D::Error> {
    let elements = Vec::<Value>::deserialize(deserializer)?;
    elements
        .iter()
        .filter(|element| {
            path.iter()
                .try_fold(*element, |value, key| value.get(key))
                .and_then(Value::as_str)
                .is_none_or(|tag| tags.contains(&tag))
        })
        .map(|element| T::deserialize(element).map_err(serde::de::Error::custom))
        .collect()
}

/// A member of a `ForwardCompatibleUnion` whose tag this build does not know.
///
/// Upstream decodes such a member to a placeholder holding only the tag and
/// refuses to encode it ("Unknown ... values are never sent"). So does this.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownUnionMember {
    /// The name of the tag property, for example `type`.
    pub tag: &'static str,
    /// The value it had.
    pub value: String,
}

impl UnknownUnionMember {
    #[doc(hidden)]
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
        Err(serde::ser::Error::custom(format_args!(
            "Unknown {} values are never sent.",
            self.tag
        )))
    }
}

/// Reads a `ForwardCompatibleOptional`, `ForwardCompatibleNullable` or
/// `OmittedWhenNull` field: anything that does not decode is `None`.
pub fn lenient_option<'de, T: DeserializeOwned, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(T::deserialize(&value).ok())
}

/// A forward-compatible key that may also be null: `None` is absent or
/// unreadable, `Some(None)` is null.
pub mod lenient_double_option {
    use super::{Deserialize, DeserializeOwned, Deserializer, Serialize, Serializer, Value};

    /// Writes the inner option; the absent case is skipped by the field attribute.
    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        crate::serde_util::double_option::serialize(value, serializer)
    }

    /// Reads a present key.
    pub fn deserialize<'de, T: DeserializeOwned, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if value.is_null() {
            return Ok(Some(None));
        }
        Ok(T::deserialize(&value).ok().map(Some))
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
