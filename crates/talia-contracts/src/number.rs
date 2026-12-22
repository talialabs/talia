//! `Schema.Number`: a JavaScript number, as upstream's JSON codec carries it.
//!
//! A finite number is a JSON number. `NaN` and the infinities, which JSON
//! cannot write, travel as the strings JavaScript prints for them.

use std::fmt;

use serde::de::{self, Unexpected, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Beyond this magnitude a double no longer holds every integer.
const MAX_EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

/// A double with upstream's wire form.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct Number(f64);

impl Number {
    #[must_use]
    pub const fn new(value: f64) -> Self {
        Self(value)
    }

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
    fn from(number: Number) -> Self {
        number.0
    }
}

/// `String(number)`.
impl fmt::Display for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&talia_json::number_to_string(self.0))
    }
}

impl Serialize for Number {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = self.0;
        if !value.is_finite() {
            return serializer.collect_str(self);
        }
        // Serializers other than `talia-json` would write a whole double as
        // `3.0`, which JavaScript never does.
        if value.fract() == 0.0 && value.abs() <= MAX_EXACT_INTEGER {
            #[allow(clippy::cast_possible_truncation)]
            return serializer.serialize_i64(value as i64);
        }
        serializer.serialize_f64(value)
    }
}

struct NumberVisitor;

impl Visitor<'_> for NumberVisitor {
    type Value = Number;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(r#"a number, "NaN", "Infinity" or "-Infinity""#)
    }

    fn visit_f64<E>(self, value: f64) -> Result<Number, E> {
        Ok(Number(value))
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_i64<E>(self, value: i64) -> Result<Number, E> {
        Ok(Number(value as f64))
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_u64<E>(self, value: u64) -> Result<Number, E> {
        Ok(Number(value as f64))
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Number, E> {
        match text {
            "NaN" => Ok(Number(f64::NAN)),
            "Infinity" => Ok(Number(f64::INFINITY)),
            "-Infinity" => Ok(Number(f64::NEG_INFINITY)),
            _ => Err(E::invalid_value(Unexpected::Str(text), &self)),
        }
    }
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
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
