use talia_model::*;
use talia_rules as rules;

use crate::support::{check, stored};

#[test]
fn matches_upstream() {
    let cases = include_str!("../data/cases_notifications.jsonl");
    check(cases, |case| match case.function {
        "notification_turn_item" => {
            let TurnItem::UserMessage(item) = case.arg("item") else {
                panic!("a user's message");
            };
            let tasks: Vec<Subagent> = case.arg("tasks");
            stored(&rules::notification_turn_item(
                *item,
                &case.arg("message"),
                &tasks,
            ))
        }
        other => panic!("no arm for {other}"),
    });
}
