use serde_json::{Value, json};
use talia_contracts::ServerProvidersItem;
use talia_rules as rules;

use crate::support::{Case, check};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_usage_windows.jsonl"), answer);
}

fn answer(case: &Case) -> Value {
    assert_eq!(case.function, "exhausted_usage_window");
    let provider: ServerProvidersItem = case.arg("provider");
    let window = rules::exhausted_usage_window(&provider, case.arg("now"), case.text("model"));
    json!(window.map(|window| window.id.as_str()))
}
