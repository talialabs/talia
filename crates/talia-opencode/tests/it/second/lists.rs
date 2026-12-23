//! A list of models that changes while the session is open (`adapter.ts`).

use serde_json::json;
use talia_provider::AdapterEvent;

use super::{SESSION, Second};

fn model(context: i64) -> serde_json::Value {
    json!({
        "providerID": "parity", "id": "parity-model", "variants": [],
        "limit": { "context": context, "output": 100 },
    })
}

/// "refreshes unknown context window after cold start via model.updated".
#[tokio::test]
async fn a_changed_list_is_what_the_running_turn_reports() {
    let mut second = Second::open().await;
    let slug = super::super::fake::selection().model.to_string();
    let (provider, id) = slug.split_once('/').unwrap();
    let listed = |context| {
        let mut listed = model(context);
        listed["providerID"] = provider.into();
        listed["id"] = id.into();
        listed
    };
    second.server.world().models = vec![listed(1000)];
    second.start("one").await;
    second.execution("session.execution.started");

    second.server.world().models = vec![listed(2000)];
    second.push("model.updated", json!({}));
    // The list is read beside the events: each step tells what is known by
    // then.
    let reported = async {
        loop {
            let tokens = json!({
                "input": 1, "output": 1, "reasoning": 0,
                "cache": { "read": 0, "write": 0 },
            });
            let step = json!({
                "sessionID": SESSION, "assistantMessageID": "msg_1",
                "finish": "stop", "cost": 0, "tokens": tokens,
            });
            second.push("session.step.ended", step);
            let window = second
                .event(|event| match event {
                    AdapterEvent::TurnUpdated { turn, .. } => {
                        let turn = serde_json::to_value(turn).unwrap();
                        turn["turnTokenUsage"]["maxTokens"]
                            .as_i64()
                            .or_else(|| turn["tokenUsage"]["maxTokens"].as_i64())
                    }
                    _ => None,
                })
                .await;
            if window == 2000 {
                break;
            }
        }
    };
    let reported = tokio::time::timeout(std::time::Duration::from_secs(20), reported);
    reported.await.expect("the newer window was never reported");
}
