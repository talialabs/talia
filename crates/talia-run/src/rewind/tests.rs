//! Upstream's own answers for made-up threads (`tests/upstream/rewind.mjs`).

use std::collections::HashSet;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_model::*;

use super::runs_off_native_branch;

fn read<T: DeserializeOwned>(json: Value) -> T {
    serde_json::from_value(json).unwrap()
}

fn run(one: &Value) -> Run {
    let ordinal = &one[1];
    read(json!({
        "id": one[0], "threadId": "thread", "ordinal": ordinal,
        "providerInstanceId": "pi", "modelSelection": {"instanceId": "pi", "model": "m"},
        "providerThreadId": if one[2] == true { "rewound" } else { "other" },
        "userMessageId": "message", "rootNodeId": null, "activeAttemptId": one[4],
        "status": one[3], "requestedAt": "2026-01-01T00:00:00.000Z", "startedAt": null,
        "completedAt": null, "checkpointId": null, "contextHandoffId": null,
    }))
}

fn attempt(one: &Value) -> RunAttempt {
    read(json!({
        "id": one[0], "runId": "run", "attemptOrdinal": 1, "rootNodeId": "node",
        "providerInstanceId": "pi", "providerThreadId": "rewound", "providerTurnId": one[1],
        "reason": "initial", "status": "completed", "startedAt": null, "completedAt": null,
    }))
}

fn turn(one: &Value) -> ProviderTurn {
    let reference = one[3]
        .as_str()
        .map(|strength| json!({"driver": "pi", "nativeId": one[2], "strength": strength}));
    read(json!({
        "id": one[0], "providerThreadId": "rewound", "nodeId": "node", "runAttemptId": one[1],
        "nativeTurnRef": reference, "ordinal": 1, "status": "completed", "startedAt": null,
        "completedAt": null,
    }))
}

#[test]
fn the_runs_a_rewind_takes_out_are_upstreams() {
    let cases: Vec<Value> =
        read(serde_json::from_str(include_str!("../../tests/upstream/rewind.json")).unwrap());
    let rewound: ProviderThreadId = "rewound".parse().unwrap();
    for (index, case) in cases.iter().enumerate() {
        let list = |name: &str| case[name].as_array().unwrap().iter();
        let runs: Vec<Run> = list("runs").map(run).collect();
        let attempts: Vec<RunAttempt> = list("attempts").map(attempt).collect();
        let turns: Vec<ProviderTurn> = list("turns").map(turn).collect();
        let retained: HashSet<&str> = list("retained").filter_map(Value::as_str).collect();
        let reporting: Option<RunId> = read(case["reporting"].clone());
        let gone = runs_off_native_branch(
            &runs,
            &attempts,
            &turns,
            &rewound,
            &retained,
            reporting.as_ref(),
        );
        let gone: Vec<Value> = gone.iter().map(|run| json!(run.id)).collect();
        assert_eq!(Value::Array(gone), case["gone"], "case {index}");
    }
}
