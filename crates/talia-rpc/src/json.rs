//! The one place JSON text is read and written, until `talia-json` (which does
//! both as JavaScript does) takes over.

use serde_json::Value;

pub(crate) fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

pub(crate) fn stringify(value: &Value) -> String {
    value.to_string()
}
