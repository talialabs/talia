use std::collections::HashSet;

use serde_json::{Value, json};

use crate::thread::{Kind, Steer, ThreadFold};
use crate::timeline::{Row, rows};

const RECORDED: &str = include_str!("../../../tests/upstream/expected/turn_times.json");

fn rows_of(items: &Value) -> Vec<Value> {
    let rows = items.as_array().unwrap().iter().map(|item| {
        json!({"position": 0, "visibility": "local", "sourceThreadId": "t",
            "sourceItemId": item["id"], "item": item})
    });
    rows.collect()
}

fn run(id: &str, times: &Value) -> Value {
    json!({"id": id, "status": "completed", "startedAt": times["startedAt"],
        "completedAt": times["completedAt"]})
}

/// Each made-up thread as the app gets it: the latest turn in the snapshot, the one before it in an
/// older page, and the lines that fold them say what the web app's say.
#[test]
fn a_fold_says_how_long_as_the_web_app_does_also_after_an_older_page() {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    for scenario in recorded["scenarios"].as_array().unwrap() {
        let mut runs = vec![run("r2", &recorded["latestRun"])];
        if !scenario["run"].is_null() {
            runs.insert(0, run("r1", &scenario["run"]));
        }
        let older = rows_of(&scenario["older"]);
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1,
            "historyCursor": "c", "hasMoreHistory": true, "projection": {"runs": runs,
            "turnItems": scenario["latest"], "visibleTurnItems": rows_of(&scenario["latest"])}});
        let mut fold = ThreadFold::new("t");
        fold.apply(serde_json::from_value(snapshot).unwrap())
            .unwrap();
        let page = json!({"items": older, "nextCursor": null, "hasMoreHistory": false});
        assert!(fold.add_older("c", serde_json::from_value(page).unwrap()));

        let folds: Vec<String> = rows(&fold.view(), &HashSet::new(), false)
            .into_iter()
            .filter_map(|row| match row {
                Row::Fold { label, .. } => Some(label),
                _ => None,
            })
            .collect();
        let expected: Vec<String> = serde_json::from_value(scenario["folds"].clone()).unwrap();
        assert_eq!(folds, expected, "{}", scenario["name"]);
    }
}

/// A message sent while the agent works says so, and waits below the work until the agent has read it.
#[test]
fn a_steer_not_read_yet_stands_where_the_web_app_puts_it() {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    let times = &recorded["runningRun"];
    for scenario in recorded["steers"].as_array().unwrap() {
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1,
            "projection": {"runs": [{"id": "r2", "status": "running",
                "startedAt": times["startedAt"]}],
            "turnItems": scenario["items"], "visibleTurnItems": rows_of(&scenario["items"])}});
        let mut fold = ThreadFold::new("t");
        fold.apply(serde_json::from_value(snapshot).unwrap())
            .unwrap();
        let rows = rows(&fold.view(), &HashSet::new(), false);

        let messages: Vec<&str> = (rows.iter())
            .filter_map(|row| match row {
                Row::Item(item) | Row::Answer(item) => {
                    matches!(item.kind, Kind::User { .. } | Kind::Assistant { .. })
                        .then_some(item.id.as_str())
                }
                _ => None,
            })
            .collect();
        let expected: Vec<String> = serde_json::from_value(scenario["messages"].clone()).unwrap();
        assert_eq!(messages, expected, "{}", scenario["steer"]);

        let steer = (rows.iter()).find_map(|row| match row {
            Row::Item(item) if item.id == "r2-steer" => Some(&item.kind),
            _ => None,
        });
        let sent = Some(Steer::Sent);
        assert!(matches!(steer, Some(Kind::User { steer, .. }) if *steer == sent));
    }
}
