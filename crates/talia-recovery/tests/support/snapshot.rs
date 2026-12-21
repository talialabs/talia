//! Reads the states `tests/upstream/run.sh` recorded.

use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_model::*;

/// The recorded cases by name.
pub fn cases() -> Vec<(String, Value)> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/expected");
    let files = std::fs::read_dir(folder).expect("the recorded cases");
    let mut cases: Vec<(String, Value)> = files
        .map(|file| {
            let text = std::fs::read_to_string(file.expect("a file").path()).expect("a case");
            let case: Value = serde_json::from_str(&text).expect("a case is JSON");
            (case["name"].as_str().expect("its name").to_owned(), case)
        })
        .collect();
    cases.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!cases.is_empty());
    cases
}

pub fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

pub fn records(thread: &Value) -> ThreadRecords {
    let mut records = ThreadRecords::of(read(&thread["thread"]));
    macro_rules! lists {
        ($($list:ident = $name:literal),* $(,)?) => { $(records.$list = read(&thread[$name]);)* };
    }
    lists!(
        runs = "runs",
        attempts = "attempts",
        nodes = "nodes",
        subagents = "subagents",
        provider_sessions = "providerSessions",
        provider_threads = "providerThreads",
        provider_turns = "providerTurns",
        runtime_requests = "runtimeRequests",
        messages = "messages",
        turn_items = "turnItems",
    );
    records
}
