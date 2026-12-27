//! What a tool call's row says once its output and diff are cut, against what
//! upstream's redesign says of the same items (`tests/upstream/record.mjs`).

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_model::TurnItem;

#[test]
fn failed_tests_and_changed_lines_are_counted_as_upstream_counts_them() -> anyhow::Result<()> {
    let recorded: Vec<Value> = serde_json::from_str(include_str!("../upstream/expected.json"))?;
    let mut differences = Vec::new();
    for case in &recorded {
        let mut item = json!({
            "id": "item", "threadId": "thread", "runId": null, "nodeId": null,
            "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
            "parentItemId": null, "ordinal": 1, "title": null, "startedAt": null,
            "completedAt": null, "updatedAt": "2026-01-01T00:00:00.000Z",
        });
        let fields = case["item"].as_object().cloned().unwrap_or_default();
        for (key, value) in fields {
            item[key] = value;
        }
        let item: TurnItem = serde_json::from_value(item)?;
        let sent = serde_json::to_value(&*talia_timeline::wire::turn_item(&Arc::new(item), false))?;
        let mut told = Map::new();
        for key in [
            "outputIndicatesFailure",
            "failedTestCount",
            "additions",
            "deletions",
        ] {
            if let Some(value) = sent.get(key) {
                told.insert(key.to_owned(), value.clone());
            }
        }
        // The pinned app's server counts neither: without them it is what it was.
        let mut without = sent.clone();
        if let Some(without) = without.as_object_mut() {
            for key in ["failedTestCount", "additions", "deletions"] {
                if case["pinned"].get(key).is_none() {
                    without.remove(key);
                }
            }
        }
        if without != case["pinned"] {
            let item: String = case["item"].to_string().chars().take(200).collect();
            differences.push(format!(
                "{item}: {without} is not {} as before",
                case["pinned"]
            ));
        }
        if Value::Object(told.clone()) != case["told"] {
            let item = case["item"].to_string();
            let item: String = item.chars().take(200).collect();
            differences.push(format!("{item}: {told:?} is not {}", case["told"]));
        }
    }
    assert!(recorded.len() > 60, "the recording has its cases");
    assert!(differences.is_empty(), "{differences:#?}");
    Ok(())
}

/// `tests/upstream/expire.mjs`.
#[test]
fn a_call_whose_output_is_deleted_keeps_what_upstream_keeps() -> anyhow::Result<()> {
    let recorded: Vec<Value> = serde_json::from_str(include_str!("../upstream/expired.json"))?;
    assert!(!recorded.is_empty());
    for case in &recorded {
        let whole = |fields: &Value| -> anyhow::Result<TurnItem> {
            let mut item = json!({
                "id": "item", "threadId": "thread", "runId": null, "nodeId": null,
                "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                "parentItemId": null, "ordinal": 1, "title": null, "startedAt": null,
                "completedAt": null, "updatedAt": "2026-01-01T00:00:00.000Z",
            });
            for (key, value) in fields.as_object().into_iter().flatten() {
                item[key] = value.clone();
            }
            Ok(serde_json::from_value(item)?)
        };
        let kept = talia_timeline::without_output(&whole(&case["item"])?);
        let kept = serde_json::to_value(kept)?;
        let theirs = serde_json::to_value(whole(&case["expired"])?)?;
        let item: String = case["item"].to_string().chars().take(200).collect();
        assert_eq!(kept, theirs, "{item}");
    }
    let message = json!({
        "id": "item", "threadId": "thread", "runId": null, "nodeId": null,
        "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "parentItemId": null, "ordinal": 1, "title": null, "startedAt": null,
        "completedAt": null, "updatedAt": "2026-01-01T00:00:00.000Z", "status": "completed",
        "type": "reasoning", "text": "Hm", "streaming": false,
    });
    let message: TurnItem = serde_json::from_value(message)?;
    assert!(talia_timeline::without_output(&message).is_none());
    Ok(())
}
