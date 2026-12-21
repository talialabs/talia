//! What upstream's `/ws` route sent and what `splitSocketFrame` returned, both
//! recorded, against this crate's engine given the same input.

use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_rpc::{Frame, PART_PREFIX, split_frame};

use crate::support::Session;

const CONVERSATIONS: &str = include_str!("../fixtures/conversations.json");
const FRAME_PARTS: &str = include_str!("../fixtures/frame-parts.json");

pub fn fixture(text: &str) -> Value {
    talia_json::parse(text).expect("the fixture is JSON")
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn fnv1a(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// `normalise` of `record.mjs`.
pub fn normalise(value: &Value) -> Value {
    match value {
        Value::String(string) if string.len() > 256 => {
            format!("<{} bytes, fnv1a {}>", string.len(), fnv1a(string)).into()
        }
        Value::Array(items) => items.iter().map(normalise).collect(),
        Value::Object(entries) => {
            let mut out: Map<String, Value> = entries
                .iter()
                .map(|(key, entry)| (key.clone(), normalise(entry)))
                .collect();
            if out.get("_tag") == Some(&json!("Interrupt")) && out.contains_key("fiberId") {
                out.insert("fiberId".into(), "<fiber id>".into());
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// `expand` of `record.mjs`: long strings are written as a repeated unit.
pub fn expand(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(expand).collect(),
        Value::Object(entries) => {
            if let Some(repeat) = entries.get("$repeat") {
                let count = repeat[1].as_u64().expect("a count");
                let count = usize::try_from(count).expect("a small count");
                return repeat[0].as_str().expect("a unit").repeat(count).into();
            }
            entries
                .iter()
                .map(|(key, entry)| (key.clone(), expand(entry)))
                .collect::<Map<_, _>>()
                .into()
        }
        other => other.clone(),
    }
}

/// A message as it is compared: as written, unless something in it cannot be.
fn comparable(message: &str) -> String {
    let parsed = talia_json::parse(message).expect("the server writes JSON");
    let normalised = normalise(&parsed);
    if normalised == parsed {
        message.to_owned()
    } else {
        talia_json::stringify(&normalised)
    }
}

/// What one step sent back, in the fixture's shape.
struct Received {
    messages: Vec<String>,
    /// `[bytes, carries the part prefix]` of each socket message.
    sizes: Vec<Value>,
    closed: Option<u16>,
}

fn received(frames: Vec<Frame>, pending: &mut String) -> Received {
    let mut out = Received {
        messages: Vec::new(),
        sizes: Vec::new(),
        closed: None,
    };
    for frame in frames {
        match frame {
            Frame::Text(text) => {
                out.sizes
                    .push(json!([text.len(), text.starts_with(PART_PREFIX)]));
                if let Some(part) = text.strip_prefix(PART_PREFIX) {
                    pending.push_str(part);
                } else {
                    pending.push_str(&text);
                    out.messages.push(comparable(pending));
                    pending.clear();
                }
            }
            Frame::Close { code, .. } => out.closed = code,
            Frame::Pong(_) => panic!("no pings were sent"),
        }
    }
    out
}

/// Runs one recorded conversation, and says where it first differs.
async fn replay(conversation: &Value) -> Result<(), String> {
    let headers = conversation["headers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
        .collect();
    let query = text(conversation, "query");
    let mut session = Session::toy(query, headers);
    let mut pending = String::new();
    for (index, step) in list(conversation, "steps").iter().enumerate() {
        let mut wait = Duration::ZERO;
        if let Some(message) = step.get("send") {
            session.send(&expand(message));
        } else if let Some(raw) = step["raw"].as_str() {
            session.connection.receive(raw);
        } else if let Some(binary) = step["binary"].as_str() {
            session.connection.receive_binary(binary.as_bytes());
        } else {
            wait = Duration::from_millis(step["wait"].as_u64().expect("a step"));
        }
        let got = received(session.after(wait).await, &mut pending);
        let expected: Vec<String> = list(step, "receive")
            .iter()
            .map(talia_json::stringify)
            .collect();
        let at = format!("step {index} of {}", list(conversation, "steps").len());
        if got.messages != expected {
            return Err(format!(
                "{at}: {step}\n  upstream: {expected:?}\n  talia:    {:?}",
                got.messages
            ));
        }
        if let Some(sizes) = step.get("messages")
            && sizes.as_array() != Some(&got.sizes)
        {
            return Err(format!(
                "{at}: message sizes\n  upstream: {sizes}\n  talia:    {:?}",
                got.sizes
            ));
        }
        let closed = step["closed"].as_u64();
        if got.closed.map(u64::from) != closed {
            return Err(format!(
                "{at}: {step}\n  upstream closed: {closed:?}\n  talia closed:    {:?}",
                got.closed
            ));
        }
    }
    Ok(())
}

#[tokio::test]
async fn conversations_go_as_upstreams_do() {
    let fixtures = fixture(CONVERSATIONS);
    let mut failures = Vec::new();
    let mut replayed = 0;
    for conversation in list(&fixtures, "conversations") {
        let name = text(conversation, "name");
        // A limit of the socket, not of the engine: see `socket`.
        if name == "a message over 100 MiB closes the socket" {
            continue;
        }
        replayed += 1;
        if let Err(difference) = replay(conversation).await {
            failures.push(format!("== {name}\n{difference}"));
        }
    }
    assert!(replayed > 80, "only {replayed} conversations");
    assert!(
        failures.is_empty(),
        "{} of {replayed} conversations differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn frames_split_as_upstream_splits_them() {
    let fixtures = fixture(FRAME_PARTS);
    let cases = list(&fixtures, "cases");
    assert!(cases.len() > 20);
    for case in cases {
        let part_bytes = case["partBytes"].as_u64().expect("a part size");
        let part_bytes = usize::try_from(part_bytes).expect("a small size");
        if let Some(input) = case["input"].as_str() {
            let parts = split_frame(input.to_owned(), part_bytes);
            assert_eq!(json!(parts), case["parts"], "{input:?} by {part_bytes}");
        } else {
            let count = case["count"].as_u64().expect("a count");
            let count = usize::try_from(count).expect("a small count");
            let parts = split_frame(text(case, "repeat").repeat(count), part_bytes);
            let lengths: Vec<usize> = parts.iter().map(String::len).collect();
            let hashes: Vec<String> = parts.iter().map(|part| fnv1a(part)).collect();
            assert_eq!(json!(lengths), case["partLengths"], "{case}");
            assert_eq!(json!(hashes), case["fnv1a"], "{case}");
        }
    }
}
