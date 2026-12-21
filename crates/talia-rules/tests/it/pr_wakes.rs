use serde_json::{Value, json};
use talia_rules as rules;

use crate::support::{check, stored};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_pr_wakes.jsonl"), |case| {
        let r = case.records();
        match case.function {
            "is_stale_pull_request_watch_wake" => json!(
                r.runs
                    .iter()
                    .map(|run| rules::is_stale_pull_request_watch_wake(r, run))
                    .collect::<Vec<_>>()
            ),
            "pull_request_watch_wake_awaits_read" => json!(
                r.runs
                    .iter()
                    .map(|run| rules::pull_request_watch_wake_awaits_read(r, run))
                    .collect::<Vec<_>>()
            ),
            "current_pull_request_watch_wake" => Value::Array(
                r.runs
                    .iter()
                    .map(|run| {
                        rules::current_pull_request_watch_wake(r, run)
                            .map_or(Value::Null, |message| stored(&message))
                    })
                    .collect(),
            ),
            other => panic!("no arm for {other}"),
        }
    });
}
