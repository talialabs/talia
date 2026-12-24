//! The result a turn declares (upstream's `orchestration-v2/runOutput.ts`):
//! which JSON Schemas are taken, which messages can be asked for one, and
//! whether what an agent handed back fits.
//!
//! A schema is read and a value checked as Effect does it upstream, since a
//! rejection tells the agent, in Effect's words, what did not fit.

mod decode;
mod import;

use std::collections::HashSet;
use std::rc::Rc;

use serde_json::Value;

use crate::import::{Importer, Node, Res};

const MAX_SCHEMA_CHARS: usize = 32_000;

/// The most of what did not fit that is told, in code units.
const MAX_DETAIL_UNITS: usize = 2_000;

const NOT_USABLE: &str = "The output schema is not a usable JSON Schema.";
const TOO_LARGE: &str = "The output schema is larger than 32000 characters.";

/// Why a submission was turned down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub problem: &'static str,
    /// What in the value did not fit.
    pub detail: Option<String>,
}

impl Rejection {
    /// `rejectionText`: as told to whoever wrote the value.
    #[must_use]
    pub fn text(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}\n{detail}", self.problem),
            None => self.problem.to_owned(),
        }
    }
}

impl decode::Definitions for Importer<'_> {
    fn definition(&mut self, key: &Rc<str>) -> Res<Node> {
        self.translate_definition(key)
    }

    fn check_reference(&mut self, reference: &Node) -> Res<()> {
        self.resolve_reference(reference, &mut HashSet::new())?;
        Ok(())
    }
}

fn compile(schema: &Value) -> Res<decode::Schema> {
    // Upstream takes `$defs` off by destructuring, which leaves nothing of a
    // schema that is no object.
    let empty = Value::Object(serde_json::Map::new());
    let schema = if schema.is_object() { schema } else { &empty };
    let mut importer = Importer::new(schema);
    let root = importer.translate_schema(schema, true)?;
    decode::Schema::build(&root, &mut importer)
}

/// The text of a schema as `JSON.stringify` writes it is this long, in code
/// units.
fn length(schema: &Value) -> usize {
    talia_json::utf16::utf16_units(&talia_json::stringify(schema)).count()
}

/// Why a declared schema cannot be used (`outputSchemaProblem`).
#[must_use]
pub fn schema_problem(schema: &Value) -> Option<&'static str> {
    if length(schema) > MAX_SCHEMA_CHARS {
        return Some(TOO_LARGE);
    }
    with_room(|| compile(schema).is_ok())
        .is_none_or(|usable| !usable)
        .then_some(NOT_USABLE)
}

/// JavaScript's `\s`, which `String.prototype.trim` takes off.
fn is_space(ch: char) -> bool {
    ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}')
}

/// Whether a message is a command its provider runs itself, which takes no
/// appended instructions (`isProviderCommand`).
#[must_use]
pub fn is_provider_command(text: &str, has_attachments: bool) -> bool {
    let text = text.trim_matches(is_space);
    if has_attachments || !text.starts_with('/') {
        return false;
    }
    ["/compact", "/logout"]
        .iter()
        .any(|command| text.eq_ignore_ascii_case(command))
        || text
            .strip_prefix("/goal")
            .is_some_and(|rest| rest.chars().next().is_none_or(is_space))
}

/// Why a message cannot be asked for a result under this schema
/// (`outputRequestProblem`).
#[must_use]
pub fn request_problem(schema: &Value, text: &str, has_attachments: bool) -> Option<&'static str> {
    if is_provider_command(text, has_attachments) {
        return Some("A command cannot be asked for a result. Ask for it in a message.");
    }
    schema_problem(schema)
}

/// Checks what was submitted against the schema its run declared
/// (`checkOutput`). The value is given back as it was submitted.
///
/// # Errors
///
/// When `json` is no JSON, the schema cannot be used or the value does not fit.
pub fn check(schema: &Value, json: &str) -> Result<Value, Rejection> {
    let refused = |problem| Rejection {
        problem,
        detail: None,
    };
    let value = talia_json::parse(json).map_err(|_| refused("`json` is not valid JSON text."))?;
    let problems = with_room(|| compile(schema).map(|schema| schema.problems(&value)).ok())
        .flatten()
        .ok_or_else(|| refused(NOT_USABLE))?;
    match problems {
        Some(problems) => Err(Rejection {
            problem: "The result does not match the schema.",
            detail: Some(cut(&problems)),
        }),
        None => Ok(value),
    }
}

/// The first 2,000 code units, a surrogate pair never cut in two.
fn cut(text: &str) -> String {
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > MAX_DETAIL_UNITS {
            return text[..at].to_owned();
        }
    }
    text.to_owned()
}

/// A schema and a value may nest a thousand deep, which needs more stack than
/// a worker thread has. `None` when no thread is to be had.
fn with_room<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn_scoped(scope, work)
            .ok()?;
        match thread.join() {
            Ok(done) => Some(done),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}
