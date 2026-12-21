//! JavaScript numbers as upstream's JSON codec writes them.

use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A `Schema.Number`: any JavaScript number.
///
/// Upstream's codec writes a finite number as a JSON number and the three
/// values JSON cannot hold as the strings `"NaN"`, `"Infinity"` and
/// `"-Infinity"`. A whole number is written without a fraction, as
/// `JSON.stringify` does, so `3` stays `3` and does not become `3.0`.
///
/// Fields that upstream restricts to integers are `u64` or `i64` instead.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct Number(f64);

/// Whole numbers up to this magnitude are exact in an `f64` and in an `i64`.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

impl Number {
    /// Wraps a value.
    #[must_use]
    pub const fn new(value: f64) -> Self {
        Self(value)
    }

    /// The value.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl From<f64> for Number {
    fn from(value: f64) -> Self {
        Self(value)
    }
}

impl From<Number> for f64 {
    fn from(value: Number) -> Self {
        value.0
    }
}

impl fmt::Display for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Serialize for Number {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = self.0;
        if value.is_nan() {
            serializer.serialize_str("NaN")
        } else if value == f64::INFINITY {
            serializer.serialize_str("Infinity")
        } else if value == f64::NEG_INFINITY {
            serializer.serialize_str("-Infinity")
        } else if value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER {
            // In range by the check above, and `-0` prints as `0` in JavaScript too.
            #[allow(clippy::cast_possible_truncation)]
            serializer.serialize_i64(value as i64)
        } else {
            serializer.serialize_f64(value)
        }
    }
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NumberVisitor;
        impl Visitor<'_> for NumberVisitor {
            type Value = Number;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a number, or \"NaN\", \"Infinity\" or \"-Infinity\"")
            }

            #[allow(clippy::cast_precision_loss)]
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Number, E> {
                Ok(Number(value as f64))
            }

            #[allow(clippy::cast_precision_loss)]
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Number, E> {
                Ok(Number(value as f64))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Number, E> {
                Ok(Number(value))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Number, E> {
                match value {
                    "NaN" => Ok(Number(f64::NAN)),
                    "Infinity" => Ok(Number(f64::INFINITY)),
                    "-Infinity" => Ok(Number(f64::NEG_INFINITY)),
                    other => Err(E::invalid_value(de::Unexpected::Str(other), &self)),
                }
            }
        }
        deserializer.deserialize_any(NumberVisitor)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Number;

    #[test]
    fn whole_numbers_have_no_fraction() {
        assert_eq!(serde_json::to_string(&Number::new(3.0)).unwrap(), "3");
        assert_eq!(serde_json::to_string(&Number::new(-0.0)).unwrap(), "0");
        assert_eq!(serde_json::to_string(&Number::new(0.5)).unwrap(), "0.5");
    }

    #[test]
    fn non_finite_values_are_strings() {
        assert_eq!(
            serde_json::to_value(Number::new(f64::NAN)).unwrap(),
            json!("NaN")
        );
        assert_eq!(
            serde_json::to_value(Number::new(f64::INFINITY)).unwrap(),
            json!("Infinity")
        );
        assert_eq!(
            serde_json::to_value(Number::new(f64::NEG_INFINITY)).unwrap(),
            json!("-Infinity")
        );
        assert!(
            serde_json::from_value::<Number>(json!("NaN"))
                .unwrap()
                .get()
                .is_nan()
        );
        assert_eq!(
            serde_json::from_value::<Number>(json!("-Infinity"))
                .unwrap()
                .get(),
            f64::NEG_INFINITY
        );
        assert!(serde_json::from_value::<Number>(json!("1")).is_err());
    }

    #[test]
    fn reads_integers_and_floats() {
        assert_eq!(serde_json::from_str::<Number>("7").unwrap().get(), 7.0);
        assert_eq!(
            serde_json::from_str::<Number>("-7.25").unwrap().get(),
            -7.25
        );
    }
}
