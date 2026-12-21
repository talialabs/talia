//! Upstream's Effect schemas, interpreted. [`schema`] looks one up by name;
//! [`Schema::decode`] gives what upstream's decoder gives, or the same failure
//! with the same text.
//!
//! The names are those of `tools/schema-ast`: an export of
//! `packages/contracts` (`ThreadId`), `rpc:<method>:payload` (or `success`,
//! `error`), `http:<group>.<endpoint>:<part>` and `mcp:<tool>:parameters`.
//!
//! # Decoded values
//!
//! A decoded value is plain JSON: absent and `undefined` properties are left
//! out, a `DateTime` is its ISO text, a `Duration` its milliseconds, bytes are
//! base64, an `Option` is `{"_tag":"Some","value":…}` or `{"_tag":"None"}`, a
//! redacted value is the value, an `Error` is `{name, message, cause?}`, a
//! non-finite number is its wire text (`"NaN"`, `"Infinity"`).
//! [`Schema::encode`] takes the same form.
//!
//! Strings are held as `talia-json` holds them, so parse requests with it.

mod ast;
mod base64;
mod check;
mod date;
mod issue;
mod js;
mod parse;
#[cfg(test)]
mod recorded;
mod settings;
mod transform;
mod union;
mod value;
mod wire;

use std::sync::OnceLock;
use std::thread;

use serde_json::Value as Json;

pub use issue::{Issue, PathKey, SchemaError};

use ast::{Data, NodeId, Root};
use parse::{Options, Parser};
use value::Value;

const DATA: &str = include_str!("../data/schemas.json");

/// Values nested no deeper than this are decoded on the caller's stack.
const SHALLOW: usize = 32;
/// The stack for deeper ones; reserved, and only as much used as needed.
const DEEP_STACK: usize = 64 * 1024 * 1024;

/// Whether objects and arrays nest more than `levels` deep.
fn deeper_than(value: &Json, levels: usize) -> bool {
    let inside = |value| levels == 0 || deeper_than(value, levels - 1);
    match value {
        Json::Array(items) => items.iter().any(inside),
        Json::Object(entries) => entries.values().any(inside),
        _ => false,
    }
}

/// The embedded descriptions do not load: a transformation or predicate the
/// export names has no Rust behind it.
#[derive(Debug, thiserror::Error)]
#[error("the schema descriptions do not load: {0}")]
pub struct LoadError(String);

/// Every exported schema.
pub struct Schemas {
    data: Data,
}

/// The schemas, loaded on first use.
///
/// # Errors
///
/// When the embedded descriptions do not load, which the tests rule out.
pub fn schemas() -> Result<&'static Schemas, &'static LoadError> {
    static SCHEMAS: OnceLock<Result<Schemas, LoadError>> = OnceLock::new();
    SCHEMAS
        .get_or_init(|| {
            serde_json::from_str(DATA)
                .map(|data| Schemas { data })
                .map_err(|error| LoadError(error.to_string()))
        })
        .as_ref()
}

/// The schema of that name; `None` when there is none.
#[must_use]
pub fn schema(name: &str) -> Option<Schema> {
    schemas().ok()?.get(name)
}

impl Schemas {
    #[must_use]
    pub fn get(&'static self, name: &str) -> Option<Schema> {
        let (decode, encode, options) = match *self.data.roots.get(name)? {
            Root::Plain(decode, encode) => (decode, encode, Options::default()),
            Root::WithOptions(decode, encode, options) => (
                decode,
                encode,
                Options {
                    errors_all: options.a != 0,
                    excess_error: options.x != 0,
                },
            ),
        };
        Some(Schema {
            schemas: self,
            decode,
            encode,
            options,
        })
    }

    /// The names of all schemas.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.data.roots.keys().map(String::as_str)
    }
}

/// One schema, as upstream's server runs it: on the wire form, with the parse
/// options upstream passes.
#[derive(Clone, Copy)]
pub struct Schema {
    schemas: &'static Schemas,
    decode: NodeId,
    encode: NodeId,
    options: Options,
}

impl Schema {
    /// Decodes a received value: defaults filled in, transformations applied,
    /// excess properties handled as upstream does.
    ///
    /// # Errors
    ///
    /// The issues upstream reports, whose `Display` is upstream's text.
    pub fn decode(&self, input: &Json) -> Result<Json, SchemaError> {
        self.run(self.decode, false, input)
    }

    /// Encodes a decoded value into its wire form.
    ///
    /// # Errors
    ///
    /// When the value does not fit the schema.
    pub fn encode(&self, value: &Json) -> Result<Json, SchemaError> {
        self.run(self.encode, true, value)
    }

    fn run(&self, node: NodeId, encoding: bool, input: &Json) -> Result<Json, SchemaError> {
        // A deeply nested value recurses further than a worker's stack holds.
        if deeper_than(input, SHALLOW) {
            let deep = thread::scope(|scope| {
                thread::Builder::new()
                    .stack_size(DEEP_STACK)
                    .spawn_scoped(scope, || self.run_here(node, encoding, input))
                    .map(|handle| handle.join())
            });
            return match deep {
                Ok(Ok(result)) => result,
                Ok(Err(panic)) => std::panic::resume_unwind(panic),
                // No thread to be had: the value is not worth the process.
                Err(_) => Err(SchemaError::new(parse::too_deep())),
            };
        }
        self.run_here(node, encoding, input)
    }

    fn run_here(&self, node: NodeId, encoding: bool, input: &Json) -> Result<Json, SchemaError> {
        let parser = Parser {
            nodes: &self.schemas.data.nodes,
            options: self.options,
            encoding,
        };
        let mut result = parser.parse(node, Some(Value::from_json(input)), 0);
        // A `null` to encode may stand for `undefined`.
        if encoding && input.is_null() && result.is_err() {
            result = parser.parse(node, Some(Value::Undefined), 0).or(result);
        }
        match result {
            Ok(output) => Ok(output.map_or(Json::Null, |value| value.to_plain_json())),
            Err(issue) => Err(SchemaError::new(issue)),
        }
    }
}
