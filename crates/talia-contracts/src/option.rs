//! `Schema.Option`: an Effect `Option`, which is an object on the wire and
//! never `null`.
//!
//! ```json
//! { "_tag": "Some", "value": 3 }
//! { "_tag": "None" }
//! ```

use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// An `Option` that keeps Effect's tagged form. `Some` of a `null` stays apart
/// from `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct EffectOption<T>(pub Option<T>);

impl<T> EffectOption<T> {
    #[must_use]
    pub fn into_option(self) -> Option<T> {
        self.0
    }
}

impl<T> From<Option<T>> for EffectOption<T> {
    fn from(value: Option<T>) -> Self {
        Self(value)
    }
}

impl<T> From<EffectOption<T>> for Option<T> {
    fn from(option: EffectOption<T>) -> Self {
        option.0
    }
}

impl<T: Serialize> Serialize for EffectOption<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let fields = 1 + usize::from(self.0.is_some());
        let mut object = serializer.serialize_struct("Option", fields)?;
        match &self.0 {
            Some(value) => {
                object.serialize_field("_tag", "Some")?;
                object.serialize_field("value", value)?;
            }
            None => object.serialize_field("_tag", "None")?,
        }
        object.end()
    }
}

/// The two shapes, for reading.
#[derive(Deserialize)]
#[serde(tag = "_tag")]
enum Tagged<T> {
    Some { value: T },
    None,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for EffectOption<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(match Tagged::deserialize(deserializer)? {
            Tagged::Some { value } => Some(value),
            Tagged::None => None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::EffectOption;

    #[test]
    fn uses_the_tagged_form() {
        assert_eq!(
            serde_json::to_value(EffectOption(Some(3))).unwrap(),
            json!({"_tag": "Some", "value": 3})
        );
        assert_eq!(
            serde_json::to_value(EffectOption::<u8>(None)).unwrap(),
            json!({"_tag": "None"})
        );
        assert_eq!(
            serde_json::from_value::<EffectOption<u8>>(json!({"_tag": "Some", "value": 3}))
                .unwrap()
                .0,
            Some(3)
        );
        assert_eq!(
            serde_json::from_value::<EffectOption<u8>>(json!({"_tag": "None"}))
                .unwrap()
                .0,
            None
        );
        assert!(serde_json::from_value::<EffectOption<u8>>(json!(null)).is_err());
    }

    #[test]
    fn a_null_value_inside_some_is_kept() {
        let value = serde_json::from_value::<EffectOption<Option<u8>>>(
            json!({"_tag": "Some", "value": null}),
        )
        .unwrap();
        assert_eq!(value.0, Some(None));
    }
}
