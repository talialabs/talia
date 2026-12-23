//! Against what upstream's own functions answer (`tests/oracle/rules.mjs`).

use serde_json::{Value, json};
use talia_muse::{
    catalog, is_usage_limit, limits, parse_version, presentation, protocol, reset_at,
};

fn cases(name: &str) -> Vec<(Value, Value)> {
    let all: Value = serde_json::from_str(include_str!("../fixtures/rules.json")).unwrap();
    let cases = all[name].as_array().unwrap();
    assert!(!cases.is_empty());
    cases
        .iter()
        .map(|case| (case["input"].clone(), case["output"].clone()))
        .collect()
}

#[test]
fn efforts_of_a_model() {
    for (input, output) in cases("capabilities") {
        let mut model = json!({
            "modelId": "m",
            "displayLabel": "M",
            "providerId": "meta",
            "isDefault": false,
        });
        model
            .as_object_mut()
            .unwrap()
            .extend(input.as_object().unwrap().clone());
        let listed = catalog::models(&json!({ "providerId": "meta", "models": [model] })).unwrap();
        assert_eq!(listed[0]["capabilities"], output, "{input}");
    }
    for (input, output) in cases("effort") {
        let found = catalog::resolve_effort(&input[0], input[1].as_str());
        assert_eq!(json!(found), output, "{input}");
    }
}

#[test]
fn tool_calls() {
    for (input, output) in cases("tools") {
        let item = protocol::item(&input).unwrap();
        let status = presentation::item_status(&item);
        assert_eq!(status, output["status"], "{input}");
        assert_eq!(
            presentation::is_command(&item),
            output["command"],
            "{input}"
        );
        let shown = Value::Object(presentation::tool_presentation(&item, status));
        assert_eq!(shown, output["presentation"], "{input}");
    }
}

#[test]
fn approvals() {
    for (input, output) in cases("approvals") {
        let choices: Vec<protocol::Choice> = serde_json::from_value(input.clone()).unwrap();
        let found: Vec<Value> = protocol::approval_choices(&choices)
            .into_iter()
            .map(|(decision, choice)| json!([decision, choice.choice_id]))
            .collect();
        assert_eq!(json!(found), output["choices"], "{input}");
        let options: Vec<Value> = protocol::approval_options(&choices)
            .into_iter()
            .map(|(decision, label)| json!({ "decision": decision, "label": label }))
            .collect();
        assert_eq!(json!(options), output["options"], "{input}");
    }
}

#[test]
fn versions_and_limits() {
    for (input, output) in cases("versions") {
        let found = parse_version(input.as_str().unwrap());
        assert_eq!(json!(found), output, "{input}");
    }
    for (input, output) in cases("refusals") {
        assert_eq!(json!(is_usage_limit(input.as_str())), output, "{input}");
    }
    for (input, output) in cases("resets") {
        let found = reset_at(
            Some(&input[0]).filter(|it| !it.is_null()),
            input[1].as_f64().unwrap(),
            input[2].as_f64(),
            input[3].as_str(),
        );
        assert_eq!(json!(found), output, "{input}");
    }
}

#[test]
fn usage_reports() {
    for (input, output) in cases("reports") {
        assert_eq!(
            talia_json::stringify(&limits(&input)),
            talia_json::stringify(&output),
            "{input}"
        );
    }
}
