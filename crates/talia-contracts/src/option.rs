//! Effect's `Option` on the wire.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A `Schema.Option(T)`.
///
/// It is not a nullable value on the wire: it is `{"_tag":"Some","value":x}` or
/// `{"_tag":"None"}`. Fields upstream declares with `NullOr` or as optional keys
/// are plain `Option<T>` in the generated code; only `Schema.Option` uses this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct EffectOption<T>(pub Option<T>);

impl<T> EffectOption<T> {
    /// The value as a standard `Option`.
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
    fn from(value: EffectOption<T>) -> Self {
        value.0
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "_tag")]
enum Wire<T> {
    Some { value: T },
    None,
}

impl<T: Serialize> Serialize for EffectOption<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Some(value) => Wire::Some { value }.serialize(serializer),
            None => Wire::<&T>::None.serialize(serializer),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for EffectOption<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(match Wire::<T>::deserialize(deserializer)? {
            Wire::Some { value } => Some(value),
            Wire::None => None,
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
