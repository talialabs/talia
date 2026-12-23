use serde_json::{Value, json};
use talia_rules as rules;

use crate::support::{Case, check};

#[test]
fn a_task_that_will_wake_the_thread_is_upstreams() {
    check(include_str!("../data/cases_wakes.jsonl"), answer);
}

fn answer(case: &Case) -> Value {
    assert_eq!(case.function, "delegated_task_will_wake");
    let records = case.records();
    json!(rules::delegated_task_will_wake(
        &records.thread,
        &records.runs,
        &records.subagents
    ))
}
