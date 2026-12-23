//! Claude's subagents over ACP, as upstream reads them
//! (`tests/oracle/claude.mjs`).

use serde_json::{Value, json};
use talia_acp::flavor::SubagentStatus;
use talia_acp::model::{CallStatus, ToolCall};
use talia_acp_registry::claude::subagent;

#[test]
fn an_agent_call_with_a_prompt_is_a_subagent_and_one_without_waits() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/claude.json")).unwrap();
    let cases = cases.as_array().unwrap();
    for case in cases {
        let mut call = ToolCall {
            id: "t".to_owned(),
            status: match case["status"].as_str() {
                Some("pending") => Some(CallStatus::Pending),
                Some("inProgress") => Some(CallStatus::InProgress),
                Some("completed") => Some(CallStatus::Completed),
                Some("failed") => Some(CallStatus::Failed),
                _ => None,
            },
            ..ToolCall::default()
        };
        for (key, given) in [("name", "name"), ("rawInput", "rawInput"), ("meta", "meta")] {
            if let Some(value) = case.get(given) {
                call.data.insert(key.to_owned(), value.clone());
            }
        }
        let read = subagent(&call);
        // A provisional call is one that is given neither title nor prompt.
        let provisional = read
            .as_ref()
            .is_some_and(|it| it.prompt.is_empty() && it.title.is_none());
        assert_eq!(json!(provisional), case["provisional"], "{case}");
        let read = read.filter(|_| !provisional).map(|read| {
            let status = match read.status {
                SubagentStatus::Running => "running",
                SubagentStatus::Completed => "completed",
                SubagentStatus::Failed => "failed",
                _ => "other",
            };
            json!({
                "nativeTaskId": read.task,
                "childSessionId": read.session,
                "prompt": read.prompt,
                "title": read.title,
                "model": read.model,
                "status": status,
                "result": read.result,
            })
        });
        assert_eq!(read.unwrap_or(Value::Null), case["report"], "{case}");
    }
}
