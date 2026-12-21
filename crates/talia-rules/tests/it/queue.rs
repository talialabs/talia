use serde_json::{Value, json};
use talia_model::*;
use talia_rules as rules;

use crate::support::{check, events_json, id, run_ids, stored};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_queue.jsonl"), |case| {
        let r = case.records();
        match case.function {
            "is_automatic_completion_run" => json!(
                r.runs
                    .iter()
                    .map(|run| rules::is_automatic_completion_run(r, run))
                    .collect::<Vec<_>>()
            ),
            "queued_runs_in_delivery_order" => run_ids(rules::queued_runs_in_delivery_order(r)),
            "next_queued_run" => id(rules::next_queued_run(r), |run| run.id.to_string()),
            "follows_current_conversation" => json!(
                std::iter::once(None)
                    .chain(r.messages.iter().map(Some))
                    .map(rules::follows_current_conversation)
                    .collect::<Vec<_>>()
            ),
            "queued_run_model_selection" => Value::Array(
                r.runs
                    .iter()
                    .map(|run| stored(rules::queued_run_model_selection(r, run)))
                    .collect(),
            ),
            "queue_tail_model_selection" => stored(rules::queue_tail_model_selection(r)),
            "queued_run_cancellation_events" => {
                let run = r
                    .runs
                    .iter()
                    .find(|run| run.id.as_str() == case.text("run"))
                    .expect("the run");
                events_json(&rules::queued_run_cancellation_events(
                    r,
                    run,
                    case.arg("now"),
                ))
            }
            other => panic!("no arm for {other}"),
        }
    });
}
