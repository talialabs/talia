//! The one place through which everything passes that a scripted server is asked, and every
//! answer a test or a scene makes up for it. Scripted answers hide a request no server has: the
//! button does nothing for a person and the test is green.
//!
//! Debug builds only, so nothing of it is in the shipped app. The names are read from
//! `crates/talia-contracts/schema/rpc.json` when a test runs; nothing is copied here.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;
use talia_native_client::{Action, Event, News, Refusal};

/// Sent under a name the server does not have, and being repaired. Take each out with its repair.
const KNOWN_WRONG: [&str; 0] = [];

/// A request the scripted server was sent. `name` is a method of the RPC, `payload` what goes
/// with it.
fn request(name: &str, payload: &Value) {
    crate::wire_contract::request(name, payload);
    assert!(
        has(name),
        "the app asks for `{name}`, which the server does not have"
    );
}

/// An answer a test or a scene made up for the request `name` with `payload`. A stream says this
/// once for each value, and for the refusal it ends with.
fn answer(name: &str, payload: &Value, answer: Result<&Value, &Refusal>) {
    let _ = payload;
    crate::wire_contract::answer(name, answer);
}

fn has(name: &str) -> bool {
    static METHODS: OnceLock<Vec<String>> = OnceLock::new();
    let methods = METHODS.get_or_init(|| {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../crates/talia-contracts/schema/rpc.json"
        );
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let schema: Value = serde_json::from_str(&text).unwrap_or_default();
        let methods: Vec<String> = (schema["methods"].as_array().into_iter().flatten())
            .filter_map(|one| one["method"].as_str().map(str::to_owned))
            .collect();
        assert!(!methods.is_empty(), "no methods in {path}");
        methods
    });
    // A path is a route over HTTP and no method of the RPC.
    name.starts_with('/')
        || KNOWN_WRONG.contains(&name)
        || methods.iter().any(|one| one == name)
}

/// What one screen's scripted server was asked, so that an answer is known by its request.
#[derive(Default)]
pub(crate) struct Asked {
    calls: HashMap<u64, (&'static str, Value)>,
    streams: HashMap<u64, (&'static str, Value)>,
}

impl Asked {
    pub(crate) fn sent(&mut self, action: &Action) {
        let (asked, number, name, payload) = match action {
            Action::Call { number, call } => (&mut self.calls, number, call.method, &call.payload),
            Action::Follow { number, follow } => {
                (&mut self.streams, number, follow.method, &follow.payload)
            }
            _ => return,
        };
        request(name, payload);
        asked.insert(*number, (name, payload.clone()));
    }

    pub(crate) fn heard(&self, event: &Event) {
        match event {
            Event::Answered { number, answer: it } => {
                if let Some((name, payload)) = self.calls.get(number) {
                    answer(name, payload, it.as_ref());
                }
            }
            Event::Streamed { number, news } => {
                let Some((name, payload)) = self.streams.get(number) else {
                    return;
                };
                match news {
                    News::Values(values) => {
                        for value in values {
                            answer(name, payload, Ok(value));
                        }
                    }
                    News::Ended(Some(refusal)) => answer(name, payload, Err(refusal)),
                    News::Ended(None) | News::Again => {}
                }
            }
            _ => {}
        }
    }
}
