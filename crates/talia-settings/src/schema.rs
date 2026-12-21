//! Upstream's schemas, through `talia-schema`.

use serde_json::{Value, json};
use talia_schema::{Schema, SchemaError};

/// The schema descriptions do not hold a name this crate needs.
#[derive(Debug, thiserror::Error)]
#[error("talia-schema has no schema named {0}")]
pub struct MissingSchema(&'static str);

fn named(name: &'static str) -> Result<Schema, MissingSchema> {
    talia_schema::schema(name).ok_or(MissingSchema(name))
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failed {
    #[error(transparent)]
    Missing(#[from] MissingSchema),
    #[error(transparent)]
    Schema(#[from] SchemaError),
}

pub(crate) fn decode(name: &'static str, input: &Value) -> Result<Value, Failed> {
    Ok(named(name)?.decode(input)?)
}

#[expect(dead_code, reason = "for the update methods")]
pub(crate) fn encode(name: &'static str, value: &Value) -> Result<Value, Failed> {
    Ok(named(name)?.encode(value)?)
}

pub(crate) fn accepts(name: &'static str, input: &Value) -> bool {
    decode(name, input).is_ok()
}

/// `DEFAULT_SERVER_SETTINGS`.
pub(crate) fn default_settings() -> Result<Value, Failed> {
    decode("ServerSettings", &json!({}))
}
