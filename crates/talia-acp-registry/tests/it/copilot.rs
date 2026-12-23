//! Copilot's subagents, as upstream reads them (`tests/oracle/copilot.mjs`).

use serde_json::{Value, json};
use talia_acp::flavor::{Rewrite, SessionNotice, SubagentStatus};
use talia_acp::model::{CallStatus, ToolCall};
use talia_acp_registry::copilot::{Routing, client_meta, notice, subagent};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/copilot.json")).unwrap()
}

#[test]
fn notifications_say_whose_an_update_is_and_when_a_subagent_ends() {
    let fixture = fixture();
    assert_eq!(client_meta(), fixture["meta"]);
    let mut routing = Routing::default();
    for (at, step) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        if let Some(event) = step.get("event") {
            let ended = routing.notified("github.com/copilot/sessionEvent", event);
            let ended = ended.map(|end| {
                json!({
                    "sessionId": event["sessionId"],
                    "childSessionId": end.session,
                    "status": end.status,
                    "result": end.result,
                })
            });
            assert_eq!(ended.unwrap_or(Value::Null), step["ends"], "step {at}");
        } else {
            let mut params = step["update"].as_object().unwrap().clone();
            assert!(routing.update(&mut params));
            assert_eq!(Value::Object(params), step["becomes"], "step {at}");
        }
    }
}

#[test]
fn notifications_say_when_copilot_works_is_idle_and_has_compacted() {
    let fixture = fixture();
    let mut said = 0;
    for (at, step) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        let Some(event) = step.get("event") else {
            continue;
        };
        let noticed = notice("github.com/copilot/sessionEvent", event).map(|(session, notice)| {
            let word = match notice {
                SessionNotice::Compacted => "compacted",
                SessionNotice::Working => "working",
                SessionNotice::Idle => "idle",
            };
            said += 1;
            json!([session, word])
        });
        assert_eq!(noticed.unwrap_or(Value::Null), step["notices"], "step {at}");
    }
    assert!(said >= 5);
}

#[test]
fn a_call_with_an_agent_and_a_prompt_is_a_subagent() {
    for case in fixture()["calls"].as_array().unwrap() {
        let status = match case["status"].as_str().unwrap() {
            "pending" => CallStatus::Pending,
            "inProgress" => CallStatus::InProgress,
            "completed" => CallStatus::Completed,
            _ => CallStatus::Failed,
        };
        let data = json!({"rawInput": case["rawInput"], "rawOutput": {"content": "Found it."}});
        let call = ToolCall {
            id: "t".to_owned(),
            kind: None,
            title: None,
            status: Some(status),
            command: None,
            detail: None,
            data: data.as_object().unwrap().clone(),
            changed_paths: None,
            approval_command: None,
        };
        let report = subagent(&call).map(|report| {
            assert_ne!(report.status, SubagentStatus::Idle);
            json!({
                "nativeTaskId": report.task,
                "childSessionId": report.session,
                "prompt": report.prompt,
                "title": report.title,
                "model": report.model,
                "status": report.status,
                "result": report.result,
            })
        });
        assert_eq!(report.unwrap_or(Value::Null), case["report"], "{case}");
    }
}
