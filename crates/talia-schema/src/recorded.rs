//! Each hand-written predicate and transformation against upstream's own, on
//! inputs `tools/schema-ast/lib/inputs.mjs` chose for its edges.

use serde::Deserialize;
use serde_json::Value as Json;

use crate::ast::{Literal, NodeId};
use crate::check::{Predicate, Verdict};
use crate::transform::{Decoder, Transform};
use crate::value::Value;

const FUNCTIONS: &str = include_str!("../tests/data/functions.jsonl");

/// The recorded transformations decode with no other schema.
struct NoDecoder;

impl Decoder for NoDecoder {
    fn accepts(&self, _: NodeId, _: &Value) -> bool {
        false
    }
}

fn value(json: &Json) -> Value {
    Literal::deserialize(json).expect("a constant").0
}

fn verdict(predicate: &Predicate, input: Value) -> Json {
    match predicate.run(&input) {
        Verdict::Pass => Json::Bool(true),
        Verdict::Fail => Json::Bool(false),
        Verdict::Message(message) => Json::String(message),
    }
}

fn outcome(transform: &Transform, input: Value) -> Json {
    match transform.apply(&NoDecoder, Some(input)) {
        Ok(Some(value)) => serde_json::json!({ "v": value.to_plain_json() }),
        Ok(None) => serde_json::json!({ "none": true }),
        Err(issue) => serde_json::json!({ "e": issue.to_string() }),
    }
}

#[test]
fn functions_match_upstream() {
    let mut total = 0;
    let mut mismatches = Vec::new();
    for line in FUNCTIONS.lines() {
        let line = talia_json::parse(line).expect("a line of cases");
        let spec = line.get("check").or_else(|| line.get("transform"));
        let spec = spec.expect("a description");
        let cases = line["c"].as_array().expect("cases");
        for case in cases {
            let input = value(&case[0]);
            let actual = if line.get("check").is_some() {
                verdict(&Predicate::deserialize(spec).expect("a predicate"), input)
            } else {
                outcome(&Transform::deserialize(spec).expect("a transform"), input)
            };
            total += 1;
            if talia_json::stringify(&actual) != talia_json::stringify(&case[1]) {
                mismatches.push(format!(
                    "{spec}\n  input    {}\n  upstream {}\n  talia    {actual}",
                    case[0], case[1]
                ));
            }
        }
    }
    assert!(total > 500, "only {total} cases");
    let shown: Vec<&str> = mismatches.iter().take(40).map(String::as_str).collect();
    assert!(
        mismatches.is_empty(),
        "{} of {total} cases differ\n{}",
        mismatches.len(),
        shown.join("\n")
    );
}
