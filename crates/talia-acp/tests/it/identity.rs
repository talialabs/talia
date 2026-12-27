//! Which tool of which server a call is, as upstream recorded it.

use serde_json::{Value, json};
use talia_acp::model::{ToolCall, mcp_identity};

#[test]
fn a_call_of_a_server_tool_is_told_as_upstream_tells_it() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/identity.json")).unwrap();
    for case in cases {
        let mut call = ToolCall {
            command: case["command"].as_str().map(str::to_owned),
            ..ToolCall::default()
        };
        if let Some(data) = case["data"].as_object() {
            call.data = data.clone();
        }
        if let Some(title) = case["title"].as_str() {
            call.data.insert("title".to_owned(), title.into());
        }
        let read = mcp_identity(&call).map_or(Value::Null, |identity| {
            let mut read = json!({ "server": identity.server, "tool": identity.tool });
            if let Some(input) = identity.input {
                read["input"] = input.into();
            }
            read
        });
        assert_eq!(read, case["identity"], "{case}");
    }
}

/// The same calls by an agent that was given talia's names: they are stored
/// with upstream's.
#[test]
fn a_call_by_talias_names_is_the_same_call() {
    for (title, tool) in [
        ("mcp__talia__thread_send", "t3_thread_send"),
        ("talia.preview_open", "preview_open"),
        ("Run mcp_talia_thread_queue", "t3_queue"),
        ("thread_list (talia MCP Server)", "t3_thread_list"),
    ] {
        let mut call = ToolCall::default();
        call.data.insert("title".to_owned(), title.into());
        let identity = mcp_identity(&call).unwrap_or_else(|| panic!("{title}"));
        let read = (identity.server.as_str(), identity.tool.as_str());
        assert_eq!(read, ("t3-code", tool), "{title}");
    }
    // Another server's, however much it sounds like this one's.
    let mut call = ToolCall::default();
    let title = "mcp__talia-notes__thread_send";
    call.data.insert("title".to_owned(), title.into());
    let identity = mcp_identity(&call).unwrap();
    assert_eq!(identity.server, "talia-notes");
    assert_eq!(identity.tool, "thread_send");
}
