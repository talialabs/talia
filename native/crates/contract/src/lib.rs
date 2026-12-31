//! A JSON value against upstream's contracts (`crates/talia-contracts/schema`): what a test or a
//! scene sends, and what it answers with. Stricter than upstream's decoder, which drops a field it
//! does not know without a word: here that is a fault, as is a wrong name, value, type or `null`.
//!
//! Test code only: the schema is compiled in, and the app that ships has neither.

use std::collections::HashSet;
use std::sync::OnceLock;

use serde_json::{Map, Value};

mod additions;
mod walk;

/// How many faults one message names.
const SHOWN: usize = 6;

struct Contracts {
    methods: Vec<Value>,
    /// How many of them are the pin's; those after them are additions.
    pinned: usize,
    definitions: Map<String, Value>,
}

#[expect(
    clippy::expect_used,
    reason = "compiled in: it cannot be read wrongly later"
)]
fn contracts() -> &'static Contracts {
    static READ: OnceLock<Contracts> = OnceLock::new();
    READ.get_or_init(|| {
        let rpc = include_str!("../../../../crates/talia-contracts/schema/rpc.json");
        let schema =
            include_str!("../../../../crates/talia-contracts/schema/contracts.schema.json");
        let mut rpc: Value = serde_json::from_str(rpc).expect("rpc.json");
        let mut schema: Value = serde_json::from_str(schema).expect("contracts.schema.json");
        let Value::Array(mut methods) = rpc["methods"].take() else {
            panic!("rpc.json has no methods");
        };
        let Value::Object(mut definitions) = schema["$defs"].take() else {
            panic!("contracts.schema.json has no definitions");
        };
        let pinned = methods.len();
        additions::add(&mut methods, &mut definitions);
        Contracts {
            methods,
            pinned,
            definitions,
        }
    })
}

fn method(name: &str) -> Result<&'static Value, String> {
    let methods = &contracts().methods;
    methods
        .iter()
        .find(|method| method["method"] == name)
        .ok_or_else(|| format!("{name}: no method of the contracts has this name"))
}

/// Whether the method answers with a stream; `None` for a name the contracts do not have.
#[must_use]
pub fn is_stream(name: &str) -> Option<bool> {
    method(name).ok().map(|method| method["stream"] == true)
}

/// The fields that a request over the socket can have and the pin's schema of it does not know:
/// the method and the field. Of a method that the pin does not have, all of them.
#[must_use]
pub fn added_to_requests() -> Vec<(String, String)> {
    let Contracts {
        methods,
        pinned,
        definitions,
    } = contracts();
    let mut added = Vec::new();
    for (index, method) in methods.iter().enumerate() {
        let name = method["method"].as_str().unwrap_or_default();
        // An HTTP route: its handler reads what was sent.
        if name.starts_with('/') {
            continue;
        }
        let mut names = HashSet::new();
        walk::reached(definitions, &method["payload"], &mut names);
        let fields = additions::fields().filter(|(definition, _)| names.contains(definition));
        added.extend(fields.map(|(_, field)| (name.to_owned(), field.to_owned())));
        if index >= *pinned {
            let own = &walk::resolve(definitions, &method["payload"])["properties"];
            let own = own.as_object().into_iter().flat_map(Map::keys);
            added.extend(own.map(|field| (name.to_owned(), field.clone())));
        }
    }
    added
}

/// How a shortened value is read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// A required field that is not there is a fault.
    Fault,
    /// The test says that it shortened the value: fields may be left out. A wrong name or value is
    /// a fault all the same.
    Allowed,
}

fn against(
    name: &str,
    part: &str,
    schema: &Value,
    value: &Value,
    missing: Missing,
) -> Result<(), String> {
    let faults = walk::faults(&contracts().definitions, schema, value, missing);
    if faults.is_empty() {
        return Ok(());
    }
    let more = faults.len().saturating_sub(SHOWN);
    let mut said = faults
        .into_iter()
        .take(SHOWN)
        .collect::<Vec<_>>()
        .join("; ");
    if more > 0 {
        said = format!("{said}; and {more} more");
    }
    Err(format!("{name} {part}: {said}"))
}

/// The payload of a request.
///
/// # Errors
///
/// The method, the path in the payload and what is wrong there.
pub fn check(name: &str, payload: &Value) -> Result<(), String> {
    let schema = &method(name)?["payload"];
    // `Call::command` leaves the id open and the client fills it in before it is sent.
    if name == "orchestration.dispatchCommand" && payload.get("commandId") == Some(&Value::Null) {
        let mut ready = payload.clone();
        ready["commandId"] = "command:checked".into();
        return against(name, "payload", schema, &ready, Missing::Fault);
    }
    against(name, "payload", schema, payload, Missing::Fault)
}

/// [`check`] of a request with one answer.
///
/// # Errors
///
/// As [`check`], and for a method that answers with a stream.
pub fn check_call(name: &str, payload: &Value) -> Result<(), String> {
    if method(name)?["stream"] == true {
        return Err(format!("{name}: asked for one answer, and it is a stream"));
    }
    check(name, payload)
}

/// [`check`] of a request that is followed.
///
/// # Errors
///
/// As [`check`], and for a method with one answer.
pub fn check_follow(name: &str, payload: &Value) -> Result<(), String> {
    if method(name)?["stream"] != true {
        return Err(format!("{name}: followed, and it has one answer"));
    }
    check(name, payload)
}

/// The answer of a call that succeeded.
///
/// # Errors
///
/// As [`check`], and for a method that answers with a stream.
pub fn check_answer(name: &str, answer: &Value, missing: Missing) -> Result<(), String> {
    let method = method(name)?;
    if method["stream"] == true {
        return Err(format!("{name}: answered once, and it is a stream"));
    }
    against(name, "answer", &method["success"], answer, missing)
}

/// One item of a stream.
///
/// # Errors
///
/// As [`check`], and for a method with one answer.
pub fn check_item(name: &str, item: &Value, missing: Missing) -> Result<(), String> {
    let method = method(name)?;
    if method["stream"] != true {
        return Err(format!("{name}: a stream's item, and it has one answer"));
    }
    against(name, "item", &method["success"], item, missing)
}

/// An error as the server writes it.
///
/// # Errors
///
/// As [`check`].
pub fn check_error(name: &str, error: &Value, missing: Missing) -> Result<(), String> {
    let schema = &method(name)?["error"];
    against(name, "error", schema, error, missing)
}

/// The `_tag` of a refusal that a test makes up: one of the method's errors, or one the client
/// makes itself (no connection, a stream that is asked again, a defect).
///
/// # Errors
///
/// When no error of the method has this tag.
pub fn check_refusal(name: &str, tag: &str) -> Result<(), String> {
    let schema = &method(name)?["error"];
    if matches!(tag, "" | "NotReached" | "Stalled") {
        return Ok(());
    }
    let tags = walk::tags(&contracts().definitions, schema);
    if tags.contains(&tag) {
        return Ok(());
    }
    Err(format!(
        "{name} error: no error of this method is called `{tag}`; it has {}",
        tags.join(", ")
    ))
}
