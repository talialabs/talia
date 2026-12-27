//! Reads `tests/data/` and compares every case of a group.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_model::*;

fn lines(text: &str) -> Vec<Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect()
}

pub fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone())
        .unwrap_or_else(|error| panic!("{error}: cannot read {value}"))
}

fn list<T: DeserializeOwned>(records: &Value, key: &str) -> Vec<T> {
    records[key]
        .as_array()
        .map(|list| list.iter().map(read).collect())
        .unwrap_or_default()
}

fn records(json: &Value, capabilities: &[Value]) -> ThreadRecords {
    let mut records = ThreadRecords::of(read(&json["thread"]));
    records.runs = list(json, "runs");
    records.attempts = list(json, "attempts");
    records.nodes = list(json, "nodes");
    records.subagents = list(json, "subagents");
    records.provider_sessions = list::<Value>(json, "providerSessions")
        .into_iter()
        .map(|mut session| {
            let index = session["capabilities"].as_u64().expect("an index") as usize;
            session["capabilities"] = capabilities[index].clone();
            read(&session)
        })
        .collect();
    records.provider_threads = list(json, "providerThreads");
    records.provider_turns = list(json, "providerTurns");
    records.runtime_requests = list(json, "runtimeRequests");
    records.messages = list(json, "messages");
    records.turn_items = list(json, "turnItems");
    records.context_transfers = list(json, "contextTransfers");
    records
}

/// What a case gives the function under test.
pub struct Case<'a> {
    pub function: &'a str,
    pub args: &'a Value,
    thread: Option<&'a ThreadRecords>,
    capabilities: &'a [Value],
}

impl Case<'_> {
    pub fn records(&self) -> &ThreadRecords {
        self.thread.expect("the case names a thread")
    }

    pub fn arg<T: DeserializeOwned>(&self, name: &str) -> T {
        read(&self.args[name])
    }

    pub fn text(&self, name: &str) -> &str {
        self.args[name].as_str().expect("a string")
    }

    pub fn flag(&self, name: &str) -> bool {
        self.args[name].as_bool().expect("a bool")
    }

    pub fn capabilities(&self) -> ProviderCapabilities {
        let index = self.args["capabilities"].as_u64().expect("an index") as usize;
        read(&self.capabilities[index])
    }
}

/// The id of a found record, or `null`.
pub fn id<T>(record: Option<T>, id: impl Fn(T) -> String) -> Value {
    record.map_or(Value::Null, |record| json!(id(record)))
}

pub fn run_id(run: Option<&Run>) -> Value {
    id(run, |run| run.id.to_string())
}

pub fn run_ids<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Value {
    json!(
        runs.into_iter()
            .map(|run| run.id.as_str())
            .collect::<Vec<_>>()
    )
}

/// A value in the form upstream stores it.
pub fn stored<T: serde::Serialize>(value: &T) -> Value {
    talia_contracts::stored::to_value(value).expect("a stored value")
}

/// Event drafts as the case files record them; `occurredAt` is left out.
pub fn events_json(events: &[EventDraft]) -> Value {
    Value::Array(events.iter().map(event_json).collect())
}

pub fn event_json(event: &EventDraft) -> Value {
    json!({
        "type": event.body.kind(),
        "threadId": event.thread_id,
        "runId": event.run_id,
        "nodeId": event.node_id,
        "providerInstanceId": event.provider_instance_id,
        "payload": event.body.payload_json().expect("a payload"),
    })
}

/// Runs every case of `tests/data/cases_<group>.jsonl`.
pub fn check(cases: &str, answer: impl Fn(&Case) -> Value) {
    let capabilities = lines(include_str!("../data/capabilities.jsonl"));
    let threads: Vec<ThreadRecords> = lines(include_str!("../data/scenarios.jsonl"))
        .iter()
        .map(|json| records(json, &capabilities))
        .collect();
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in lines(cases) {
        let (function, thread, args, expected): (String, Option<usize>, Value, Value) = read(&line);
        let found = answer(&Case {
            function: &function,
            args: &args,
            thread: thread.map(|index| &threads[index]),
            capabilities: &capabilities,
        });
        // What an agent is told has talia's names, and none of upstream's.
        let told = |value: &Value| {
            let mut told = value.clone();
            talia_agent_names::told(&mut told);
            told
        };
        let alike = match function.as_str() {
            // For a person or stored. An agent that asks for it is told by talia-mcp.
            "constants" | "database_error_message" | "pending_background_work" => found == expected,
            // A message that was stored before keeps its own.
            "current_pull_request_watch_wake" => told(&found) == told(&expected),
            _ => found == told(&expected),
        };
        if !alike {
            failures.entry(function).or_default().push(format!(
                "thread {thread:?} args {args}\n  upstream {expected}\n  talia    {found}"
            ));
        }
    }
    let report: Vec<String> = failures
        .iter()
        .map(|(function, found)| {
            format!(
                "{function}: {} differ, such as\n  {}",
                found.len(),
                found[0]
            )
        })
        .collect();
    assert!(report.is_empty(), "\n{}", report.join("\n"));
}
