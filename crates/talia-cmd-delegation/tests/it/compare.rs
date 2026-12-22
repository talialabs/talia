//! Compares what a command stores with the rows it stored in upstream.

use serde_json::{Value, json};
use talia_kernel::DispatchError;
use talia_model::*;

use crate::world::{World, answer};

const LEN: usize = 36;

fn is_uuid(text: &[u8]) -> bool {
    text.iter().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}

/// The text with every random id that `known` lacks replaced by the number of
/// its first appearance, so that two servers' ids compare.
pub fn numbered(text: &str, known: &str) -> String {
    let (mut out, mut seen, mut rest) = (String::new(), Vec::new(), text);
    while let Some(first) = rest.chars().next() {
        let id = rest.get(..LEN).filter(|id| is_uuid(id.as_bytes()));
        let Some(id) = id.filter(|id| !known.contains(id)) else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        };
        let place = seen.iter().position(|other| *other == id);
        let place = place.unwrap_or_else(|| {
            seen.push(id);
            seen.len() - 1
        });
        out.push_str(&format!("uuid#{place}"));
        rest = &rest[LEN..];
    }
    out
}

/// What of an event's row the decision made.
fn event(row: &Value) -> Value {
    json!({
        "id": row["event_id"],
        "type": row["event_type"],
        "thread": row["stream_id"],
        "at": row["occurred_at"],
        "command": row["command_id"],
        "payload": row["payload_json"],
        "metadata": row["metadata_json"],
    })
}

fn effect(row: &Value) -> Value {
    json!({
        "id": row["effect_id"],
        "command": row["command_id"],
        "thread": row["thread_id"],
        "request": row["payload_json"],
        "status": row["status"],
        "at": row["available_at"],
    })
}

/// The rows as text, a line for each value, so that a difference is short.
fn lines(rows: &[Value], of: fn(&Value) -> Value, known: &str) -> Vec<String> {
    let mut text = String::new();
    for row in rows {
        for (key, value) in of(row).as_object().unwrap() {
            let value = value.as_str().unwrap_or("null");
            // One field a line: payloads are long.
            text.push_str(&format!("{key}: {}\n", value.replace(",\"", ",\n  \"")));
        }
    }
    numbered(&text, known).lines().map(str::to_owned).collect()
}

fn same(name: &str, what: &str, mine: &[String], theirs: &[String]) {
    let at = { mine.iter().zip(theirs) }.position(|(mine, theirs)| mine != theirs);
    let at = at.or((mine.len() != theirs.len()).then_some(mine.len().min(theirs.len())));
    if let Some(at) = at {
        let part = |lines: &[String]| {
            let from = at.saturating_sub(12).min(lines.len());
            lines[from..(at + 6).min(lines.len())].join("\n")
        };
        let (mine, theirs) = (part(mine), part(theirs));
        panic!("{name}: {what}, line {at}\n--- mine\n{mine}\n--- upstream\n{theirs}");
    }
}

pub fn same_events(answer: &Value, mine: &[Value], theirs: &[Value]) {
    let (name, known) = (answer["name"].as_str().unwrap(), known(answer));
    let types = |rows: &[Value]| -> Vec<String> {
        let of = |row: &Value| format!("{} {}", row["event_type"], row["stream_id"]);
        rows.iter().map(of).collect()
    };
    assert_eq!(types(mine), types(theirs), "{name}: events");
    let (mine, theirs) = (lines(mine, event, &known), lines(theirs, event, &known));
    same(name, "events", &mine, &theirs);
}

pub fn same_effects(answer: &Value, mine: &[Value], theirs: &[Value]) {
    let (name, known) = (answer["name"].as_str().unwrap(), known(answer));
    let (mine, theirs) = (lines(mine, effect, &known), lines(theirs, effect, &known));
    same(name, "effects", &mine, &theirs);
}

fn known(answer: &Value) -> String {
    answer["before"].to_string()
}

pub fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn command_of(answer: &Value) -> Command {
    let sent = answer["command"].clone();
    match serde_json::from_value::<ClientCommand>(sent.clone()) {
        Ok(command) => Command::from(command),
        // The server's own commands are no client's.
        Err(client) => serde_json::from_value::<InternalCommand>(sent)
            .map(Command::from)
            .unwrap_or_else(|internal| panic!("{client}; {internal}")),
    }
}

/// An error as `upstream-decide` describes one.
fn error_json(error: &DispatchError) -> Value {
    let (tag, cause) = match error {
        DispatchError::Dispatch { cause, .. } => ("OrchestratorDispatchError", cause.as_ref()),
        DispatchError::Rejected { cause, .. } => {
            ("OrchestratorCommandRejectedError", cause.as_ref())
        }
        DispatchError::Projection { cause, .. } => ("OrchestratorProjectionError", cause.as_ref()),
        DispatchError::Adapter { cause, .. } => {
            ("OrchestratorProviderAdapterError", cause.as_ref())
        }
        other => panic!("{other:?}"),
    };
    let mut out = json!({ "tag": tag, "message": error.to_string() });
    if let Some(cause) = cause {
        // The kernel has words of its own for a thread that is not there.
        let missing = cause.to_string();
        let missing = { missing.strip_prefix("Orchestration thread ") }
            .and_then(|rest| rest.strip_suffix(" was not found."))
            .map(|id| format!("No orchestration projection exists for thread {id}."));
        out["cause"] = json!(missing.unwrap_or_else(|| cause.to_string()));
    }
    out
}

/// Sends the case's command and checks that it stores what upstream stored, or
/// is refused with the same words.
pub async fn command_matches(name: &str) -> World {
    let answer = answer(name);
    let world = World::of(&answer).await;
    let command = command_of(&answer);
    let id = command.command_id().to_string();
    let result = world.dispatch(command).await;
    let mut upstream = answer["result"]["error"].clone();
    match result {
        Ok(_) => assert_eq!(upstream, Value::Null, "{name}: upstream refused"),
        Err(error) => {
            let fields = upstream.as_object_mut();
            let fields = fields.unwrap_or_else(|| panic!("{name}: upstream accepted: {error:?}"));
            fields.remove("fields");
            // A cause that is an error of its own reads as its message.
            if let Some(message) = upstream["cause"].get("message") {
                upstream["cause"] = message.clone();
            }
            assert_eq!(error_json(&error), upstream, "{name}");
        }
    }
    let mine = |table: &str, order: &str| {
        format!("SELECT * FROM {table} WHERE command_id = '{id}' ORDER BY {order}")
    };
    let events = world.rows(&mine("orchestration_events", "sequence")).await;
    same_events(&answer, &events, rows(&answer["events"]));
    let effects = mine("orchestration_v2_effect_outbox", "rowid");
    let effects = world.rows(&effects).await;
    same_effects(&answer, &effects, rows(&answer["effects"]));
    world
}

/// A test for each case that is one command.
macro_rules! commands {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            crate::compare::command_matches($case).await;
        }
    )*};
}
pub(crate) use commands;
