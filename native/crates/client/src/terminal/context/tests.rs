//! Held against what the web app makes of the same (`tests/upstream/terminal.mjs`).

use serde_json::Value;

use super::*;
use crate::terminal::search::occurrences;

fn expected() -> Value {
    let recorded = include_str!("../../../tests/upstream/expected/terminal.json");
    let mut value = serde_json::from_str(recorded).unwrap();
    grow(&mut value);
    value
}

/// Long runs of one letter are recorded as such.
fn grow(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(runs) = map.get("runs").and_then(Value::as_array) {
                let text: String = { runs.iter() }
                    .map(|run| {
                        let count = usize::try_from(run[1].as_u64().unwrap()).unwrap();
                        run[0].as_str().unwrap().repeat(count)
                    })
                    .collect();
                *value = Value::String(text);
                return;
            }
            map.values_mut().for_each(grow);
        }
        Value::Array(list) => list.iter_mut().for_each(grow),
        _ => {}
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

#[test]
fn a_selection_is_recorded_as_the_web_app_records_it() {
    let cases = expected();
    let cases = cases["records"].as_array().unwrap();
    assert!(cases.len() > 5);
    for case in cases {
        let selection = Selection {
            text: text(&case["text"]).to_owned(),
            row: usize::try_from(case["row"].as_u64().unwrap()).unwrap(),
            rows: text(&case["rows"]).to_owned(),
        };
        let id = "0f9a2b6c-1111-4222-8333-444455556666";
        let made = record("term-1", text(&case["name"]), &selection, id);
        let wanted = case["made"].as_object();
        assert_eq!(made.is_some(), wanted.is_some(), "{:?}", case["name"]);
        if let (Some((link, record)), Some(wanted)) = (made, wanted) {
            assert_eq!(link, text(&wanted["link"]));
            assert_eq!(record, wanted["record"]);
        }
    }
}

#[test]
fn a_query_is_found_where_the_web_app_finds_it() {
    let cases = expected();
    for case in cases["found"].as_array().unwrap() {
        let found: Vec<Value> = occurrences(text(&case["line"]), text(&case["query"]))
            .into_iter()
            .map(|(from, to)| serde_json::json!([from, to]))
            .collect();
        assert_eq!(Value::from(found), case["found"], "{case}");
    }
}
