//! Sample values of every method's payload, success and error type, and of the
//! core types. Each was read and written by upstream's codec under Node; the
//! Rust type has to read it and write exactly what upstream wrote, keys in the
//! same order.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_contracts_rpc::{METHODS, stored};

use crate::registry::round_trip;

const SAMPLES: &str = include_str!("../fixtures/samples.jsonl");

/// What a Rust type makes of one sample.
pub struct Outcome {
    /// As sent.
    wire: Result<String, String>,
    /// As stored in the database.
    stored: Result<String, String>,
}

pub fn run<T: DeserializeOwned + Serialize>(input: &str) -> Outcome {
    match serde_json::from_str::<T>(input) {
        Ok(value) => Outcome {
            wire: serde_json::to_string(&value).map_err(|error| error.to_string()),
            stored: stored::with(|| serde_json::to_string(&value))
                .map_err(|error| error.to_string()),
        },
        Err(error) => Outcome {
            wire: Err(format!("does not read: {error}")),
            stored: Err(format!("does not read: {error}")),
        },
    }
}

/// One spelling for a JSON text: key order kept, numbers as serde_json writes them.
fn canonical(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .expect("valid JSON")
        .to_string()
}

/// Where two values first differ.
fn difference(expected: &Value, got: &Value, at: &str) -> Option<String> {
    match (expected, got) {
        (Value::Object(expected), Value::Object(got)) => {
            for (key, value) in expected {
                let Some(other) = got.get(key) else {
                    return Some(format!("{at}/{key}: missing, upstream has {value}"));
                };
                if let Some(found) = difference(value, other, &format!("{at}/{key}")) {
                    return Some(found);
                }
            }
            if let Some(key) = got.keys().find(|key| !expected.contains_key(*key)) {
                return Some(format!("{at}/{key}: added {}", got[key]));
            }
            let order: Vec<&String> = expected.keys().collect();
            let found: Vec<&String> = got.keys().collect();
            (order != found).then(|| format!("{at}: key order {found:?}, upstream {order:?}"))
        }
        (Value::Array(expected), Value::Array(got)) if expected.len() == got.len() => expected
            .iter()
            .zip(got)
            .enumerate()
            .find_map(|(i, (a, b))| difference(a, b, &format!("{at}/{i}"))),
        _ => (expected != got).then(|| format!("{at}: talia has {got}, upstream has {expected}")),
    }
}

fn check(
    failures: &mut BTreeMap<String, Vec<String>>,
    name: &str,
    got: Result<String, String>,
    expected: &Value,
) {
    let expected = expected.to_string();
    let message = match got {
        Ok(got) if canonical(&got) == expected => return,
        Ok(got) => {
            let got: Value = serde_json::from_str(&got).expect("valid JSON");
            let want: Value = serde_json::from_str(&expected).expect("valid JSON");
            format!(
                "{}\n    upstream wrote {expected}",
                difference(&want, &got, "").unwrap_or_default()
            )
        }
        Err(error) => format!("{error}\n    on {expected}"),
    };
    failures.entry(name.to_owned()).or_default().push(message);
}

#[test]
fn every_sample_comes_out_as_upstream_wrote_it() {
    let mut failures = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut total = 0;
    for line in SAMPLES.lines() {
        let sample: Value = serde_json::from_str(line).unwrap();
        let target = sample["t"].as_str().unwrap();
        let input = &sample["in"];
        let Some(outcome) = round_trip(target, &input.to_string()) else {
            panic!("no type for {target}; regenerate");
        };
        total += 1;
        seen.insert(target.to_owned());
        check(
            &mut failures,
            target,
            outcome.wire,
            sample.get("out").unwrap_or(input),
        );
        if let Some(expected) = sample.get("stored") {
            check(
                &mut failures,
                &format!("stored:{target}"),
                outcome.stored,
                expected,
            );
        }
    }
    let report: Vec<String> = failures
        .iter()
        .map(|(target, messages)| {
            let first: String = messages[0].chars().take(330).collect();
            format!("{target}: {} failing, first:\n    {first}", messages.len())
        })
        .collect();
    assert!(
        report.is_empty(),
        "{} of the types differ from upstream over {total} samples:\n{}",
        report.len(),
        report
            .iter()
            .take(70)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    // A method with no samples at all would pass unnoticed.
    let unsampled: Vec<String> = METHODS
        .iter()
        .flat_map(|method| ["payload", "success"].map(|part| format!("{}#{part}", method.method)))
        .filter(|name| !seen.contains(name))
        .collect();
    // The sampler cannot satisfy every filter inside `ServerConfig.settings` at
    // once, so upstream accepts none of its samples. Its parts are sampled
    // through the settings and provider methods.
    assert_eq!(unsampled, ["server.getConfig#success"]);
}
