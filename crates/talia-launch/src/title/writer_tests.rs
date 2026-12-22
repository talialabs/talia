//! Who is asked for a text, against upstream's own `TextGeneration`
//! (`tests/upstream/text-writer.mjs`).

use serde_json::{Value, json};

use super::*;

#[test]
fn another_agent_writes_when_upstream_asks_another() {
    let recorded: Value = serde_json::from_str(include_str!("../../tests/text-writer.json"))
        .expect("the recorded cases");
    let cases = recorded["cases"].as_array().expect("cases");
    assert!(cases.len() > 40);
    for case in cases {
        let read = |key: &str| case[key].clone();
        let settings: ServerSettings = serde_json::from_value(read("settings")).unwrap();
        let providers: Vec<ProviderSnapshot> = serde_json::from_value(read("providers")).unwrap();
        let selection: ModelSelection = serde_json::from_value(read("selection")).unwrap();
        let situation = Situation {
            settings: &settings,
            providers: &providers,
            project: case["project"].as_str(),
            now: recorded["now"].as_i64().unwrap(),
            writes: &|_| true,
        };
        let (asked, error) = match situation.stand_in(&selection) {
            Ok(None) => (read("selection"), Value::Null),
            Ok(Some(writer)) => (json!(writer.selection), Value::Null),
            Err(error) => (Value::Null, json!(error.0)),
        };
        assert_eq!(asked, case["asked"], "{}", case["name"]);
        assert_eq!(error, case["error"], "{}", case["name"]);
    }
}

/// The same for a review guide, which only an agent that reads the checkout
/// writes.
#[test]
fn a_guide_is_asked_of_whom_upstream_asks() {
    let recorded: Value = serde_json::from_str(include_str!("../../tests/text-writer.json"))
        .expect("the recorded cases");
    let cases = recorded["guides"].as_array().expect("cases");
    assert!(cases.len() > 50);
    for case in cases {
        let read = |key: &str| case[key].clone();
        let settings: ServerSettings = serde_json::from_value(read("settings")).unwrap();
        let providers: Vec<ProviderSnapshot> = serde_json::from_value(read("providers")).unwrap();
        let selection: ModelSelection = serde_json::from_value(read("selection")).unwrap();
        // As it is stored: what a test case does not set is not there.
        let mut written = read("settings");
        if written["providerInstances"].is_null() {
            written["providerInstances"] = json!({});
        }
        let project = case["project"].as_str().unwrap();
        let now = recorded["now"].as_i64().unwrap();
        let writer = guide_writer(&settings, &written, &providers, project, &selection, now);
        let (asked, error) = match writer {
            Ok(writer) => (json!(writer.selection), Value::Null),
            Err(error) => (Value::Null, json!(error.0)),
        };
        assert_eq!(asked, case["asked"], "{}", case["name"]);
        assert_eq!(error, case["error"], "{}", case["name"]);
    }
}
