//! Compares what a command stores with the rows it stored in upstream.

use serde_json::{Value, json};
use talia_kernel::{DispatchError, Reactor, Write};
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

/// A log stores a prompt it has just stored once, and later names that event.
/// This server's log did not see what upstream's stored before the case.
fn without_repeated_prompts(mine: &[Value], theirs: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let payload = |row: &Value| row["payload_json"].as_str().unwrap().to_owned();
    let named =
        |text: &str| { text.split_once(",\"promptSequence\":") }.map(|(at, _)| format!("{at}}}"));
    let blank = |text: &str| {
        let prompt = serde_json::from_str::<Value>(text).unwrap()["prompt"].to_string();
        text.replacen(&format!("\"prompt\":{prompt}"), "\"prompt\":\"\"", 1)
    };
    let cut = |(mine, theirs): (&Value, &Value)| {
        let (mut mine, mut theirs) = (mine.clone(), theirs.clone());
        if let Some(text) = named(&payload(&theirs)) {
            theirs["payload_json"] = json!(text);
            let text = payload(&mine);
            mine["payload_json"] = json!(named(&text).unwrap_or_else(|| blank(&text)));
        }
        (mine, theirs)
    };
    mine.iter().zip(theirs).map(cut).unzip()
}

pub fn same_events(answer: &Value, mine: &[Value], theirs: &[Value]) {
    let (name, known) = (answer["name"].as_str().unwrap(), known(answer));
    let types = |rows: &[Value]| -> Vec<String> {
        let of = |row: &Value| format!("{} {}", row["event_type"], row["stream_id"]);
        rows.iter().map(of).collect()
    };
    assert_eq!(types(mine), types(theirs), "{name}: events");
    let (mine, theirs) = without_repeated_prompts(mine, theirs);
    let (mine, theirs) = (lines(&mine, event, &known), lines(&theirs, event, &known));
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
    // As upstream's tool reads them: along the index of the command.
    let effects = mine("orchestration_v2_effect_outbox", "effect_id");
    let effects = world.rows(&effects).await;
    same_effects(&answer, &effects, rows(&answer["effects"]));
    world
}

/// Stores what the agent of a watched case reported, the first `reported` writes,
/// tells the crate of the runs that ended, and checks that all that follows is
/// what followed in upstream.
pub async fn reaction_matches(name: &str, reported: usize) -> World {
    let answer = answer(name);
    let world = World::of(&answer).await;
    world.send_wakes().await;
    let mut ended = Vec::new();
    let mut settled = Vec::new();
    let mut before = 0;
    for write in &rows(&answer["writes"])[..reported] {
        let events: Vec<Event> = serde_json::from_value(write["events"].clone()).unwrap();
        before += events.len();
        ended.extend(events.iter().filter_map(|event| match &event.body {
            EventBody::RunUpdated(run) if run.completed_at.is_some() => Some(run.clone()),
            _ => None,
        }));
        let write = Write {
            events,
            ..Write::default()
        };
        let written = world.services.sink.get().write(write).await.unwrap();
        settled.extend(written.events);
    }
    let theirs = &rows(&answer["events"])[before..];
    let from = world.last_sequence().await;
    let hooks = world.services.delegation.get().unwrap();
    for run in &ended {
        hooks.run_ended(run).await.unwrap();
        hooks.child_run_ended(&run.thread_id, run).await.unwrap();
    }
    let reactor = &world.services.reactor;
    for event in settled.iter().filter(|event| reactor.wants(event)) {
        reactor.handle(event).await.unwrap();
        // It has a queue of its own for wakes, which nothing sends.
        let dispatcher = world.services.dispatcher.get();
        let parent = ThreadId::new("thread:parent").unwrap();
        let lock = dispatcher.lock_thread(&parent).await;
        hooks.offer_deliveries(&lock).await.unwrap();
    }
    world.wait_for(from, theirs.len()).await;
    let mine =
        format!("SELECT * FROM orchestration_events WHERE sequence > {from} ORDER BY sequence");
    same_events(&answer, &world.rows(&mine).await, theirs);
    let is_reported = |row: &&Value| {
        let command = row["command_id"].as_str().unwrap_or_default();
        command.starts_with("command:effect:")
    };
    let effects = rows(&answer["effects"])
        .iter()
        .filter(|row| !is_reported(row));
    let effects: Vec<Value> = effects.cloned().collect();
    let known = rows(&answer["before"]["tables"]["orchestration_v2_effect_outbox"]).len();
    let mine = format!(
        "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid LIMIT -1 OFFSET {known}"
    );
    same_effects(&answer, &world.rows(&mine).await, &effects);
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
