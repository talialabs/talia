//! Every recorded case: the same value, or the same text.

use serde_json::Value;
use talia_json::stringify;
use talia_schema::{Schema, SchemaError, schema, schemas};

const CASES: &str = include_str!("../data/cases.jsonl");

/// What upstream did: a value, or the text of its failure.
fn expected(case: &Value, input: &Value) -> Result<String, String> {
    match case.get("e").and_then(Value::as_str) {
        Some(text) => Err(text.to_owned()),
        None => Ok(stringify(case.get("o").unwrap_or(input))),
    }
}

fn answer(result: Result<Value, SchemaError>) -> Result<String, String> {
    result
        .map(|value| stringify(&value))
        .map_err(|error| error.message())
}

fn check(
    name: &str,
    cases: Option<&Value>,
    key: &str,
    run: impl Fn(&Value) -> Result<Value, SchemaError>,
    total: &mut usize,
    mismatches: &mut Vec<String>,
) {
    for case in cases.and_then(Value::as_array).into_iter().flatten() {
        let input = &case[key];
        let expected = expected(case, input);
        let actual = answer(run(input));
        *total += 1;
        if actual != expected {
            mismatches.push(format!(
                "{name} ({key})\n  input    {}\n  upstream {expected:?}\n  talia    {actual:?}",
                stringify(input)
            ));
        }
    }
}

#[test]
fn matches_upstream() {
    let mut total = 0;
    let mut mismatches = Vec::new();
    for line in CASES.lines() {
        let line = talia_json::parse(line).expect("a line of cases");
        let name = line["s"].as_str().expect("a name");
        let found: Schema = schema(name).unwrap_or_else(|| panic!("no schema {name}"));
        let decode = |value: &Value| found.decode(value);
        check(
            name,
            line.get("c"),
            "i",
            decode,
            &mut total,
            &mut mismatches,
        );
        let encode = |value: &Value| found.encode(value);
        check(
            name,
            line.get("x"),
            "v",
            encode,
            &mut total,
            &mut mismatches,
        );
    }
    assert!(total > 5000, "only {total} cases");
    let shown: Vec<&str> = mismatches.iter().take(40).map(String::as_str).collect();
    assert!(
        mismatches.is_empty(),
        "{} of {total} cases differ\n{}",
        mismatches.len(),
        shown.join("\n")
    );
}

#[test]
fn every_schema_loads() {
    let all = schemas().expect("the descriptions load");
    assert!(all.names().count() > 3000);
    assert!(all.names().all(|name| all.get(name).is_some()));
}
