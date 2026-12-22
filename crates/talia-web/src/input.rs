//! Decoding RPC payloads, with upstream's words for the refusals a client can
//! cause (`Schema`'s messages).

use serde_json::{Map, Value};
use talia_app::RpcError;
use talia_prims::js;

pub(crate) struct Fields<'a>(&'a Map<String, Value>);

fn refusal(expected: &str, field: &str) -> RpcError {
    RpcError::Die(format!("{expected}\n  at [\"{field}\"]"))
}

impl<'a> Fields<'a> {
    pub(crate) fn of(value: &'a Value) -> Result<Self, RpcError> {
        match value.as_object() {
            Some(object) => Ok(Self(object)),
            None => Err(RpcError::Die("Expected object".to_owned())),
        }
    }

    pub(crate) fn object(&self, field: &str) -> Result<Self, RpcError> {
        match self.0.get(field).and_then(Value::as_object) {
            Some(object) => Ok(Self(object)),
            None => Err(refusal("Expected object", field)),
        }
    }

    pub(crate) fn array(&self, field: &str) -> Result<&'a Vec<Value>, RpcError> {
        match self.0.get(field).and_then(Value::as_array) {
            Some(array) => Ok(array),
            None => Err(refusal("Expected array", field)),
        }
    }

    pub(crate) fn string(&self, field: &str) -> Result<&'a str, RpcError> {
        match self.0.get(field).and_then(Value::as_str) {
            Some(text) => Ok(text),
            None => Err(refusal("Expected string", field)),
        }
    }

    pub(crate) fn optional(&self, field: &str) -> Result<Option<&'a str>, RpcError> {
        match self.0.get(field) {
            None => Ok(None),
            Some(_) => self.string(field).map(Some),
        }
    }

    /// An optional literal `true`.
    pub(crate) fn flag(&self, field: &str) -> Result<bool, RpcError> {
        match self.0.get(field) {
            None => Ok(false),
            Some(Value::Bool(true)) => Ok(true),
            Some(_) => Err(refusal("Expected true", field)),
        }
    }

    /// `TrimmedNonEmptyString` with a maximum length.
    pub(crate) fn name(&self, field: &str, max: usize) -> Result<&'a str, RpcError> {
        let text = js::trim(self.string(field)?);
        if text.is_empty() {
            return Err(refusal(
                "Expected a value with a length of at least 1",
                field,
            ));
        }
        if js::utf16_len(text) > max {
            return Err(refusal(
                &format!("Expected a value with a length of at most {max}"),
                field,
            ));
        }
        Ok(text)
    }

    /// A whole number from `min` to `max`.
    pub(crate) fn integer(&self, field: &str, min: u64, max: u64) -> Result<u64, RpcError> {
        let number = self
            .0
            .get(field)
            .and_then(Value::as_f64)
            .ok_or_else(|| refusal("Expected number", field))?;
        if number.fract() != 0.0 {
            return Err(refusal("Expected an integer", field));
        }
        #[allow(clippy::cast_precision_loss)]
        let (low, high) = (min as f64, max as f64);
        if number < low {
            return Err(refusal(
                &format!("Expected a value greater than or equal to {min}"),
                field,
            ));
        }
        if number > high {
            return Err(refusal(
                &format!("Expected a value less than or equal to {max}"),
                field,
            ));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Ok(number as u64)
    }
}
