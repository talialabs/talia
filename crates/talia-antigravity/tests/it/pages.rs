//! A page `html_render` showed, which `agy` reports with a summary where the
//! result was.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Session};
use talia_provider::{AdapterEvent, McpSessions};

use crate::session::{agy, flavor, opening, turn};

/// What `agy` says of a call of `html_render`.
fn call(id: &str, status: &str, arguments: &Value, output: &Value) -> Value {
    json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "title": "MCP Tool html_render",
        "status": status,
        "rawInput": {"ServerName": "t3-code", "ToolName": "html_render", "Arguments": arguments},
        "rawOutput": output,
    })
}

#[tokio::test]
async fn a_shown_page_is_given_back_to_its_call() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(agy());
    let mcp = Arc::new(McpSessions::default());
    let mut session = Session::open_with(
        &agent,
        flavor(folder.path()),
        opening(None),
        Arc::clone(&mcp),
    )
    .await
    .unwrap();
    let turn = turn(&mut session, "show it", "antigravity-default");
    let thread = turn.thread_id.clone();
    let prompt = session.start(turn).await;

    // What `html_render` keeps when it runs.
    let page = |name: &str| {
        let html = format!("<p>{name}</p>");
        let arguments = json!({"title": name, "height": 320, "html": html});
        let reference =
            json!({"attachmentId": format!("{name}-html"), "title": name, "height": 320});
        mcp.record_page(
            &thread,
            arguments.as_object().unwrap(),
            &html,
            reference.clone(),
        );
        (arguments, reference)
    };
    let (shown, reference) = page("shown");
    let (lost, _) = page("lost");

    let summary = json!("Rendered the page.");
    let mut pending = call("c1", "pending", &shown, &Value::Null);
    pending["sessionUpdate"] = json!("tool_call");
    agent.update(0, "native-1", pending);
    // Said twice, as `agy` does.
    agent.update(0, "native-1", call("c1", "completed", &shown, &summary));
    agent.update(0, "native-1", call("c1", "completed", &shown, &summary));
    let refusal = json!({"error": {"message": "lost"}});
    agent.update(0, "native-1", call("c2", "failed", &lost, &refusal));
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    let events = session
        .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
        .await;

    let items: Vec<Value> = events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::TurnItemUpdated { item, .. } => serde_json::to_value(item).ok(),
            _ => None,
        })
        .filter(|item| item["toolName"] == "t3-code.html_render" && item["status"] == "completed")
        .collect();
    assert!(items.len() >= 2, "{items:?}");
    for item in &items {
        assert_eq!(item["output"], json!({"htmlRender": reference}));
    }
    // Both pages are taken: the failed call may have shown its own.
    for arguments in [&shown, &lost] {
        let arguments = arguments.as_object().unwrap();
        assert_eq!(mcp.take_page(&thread, arguments, None), None);
    }
}
