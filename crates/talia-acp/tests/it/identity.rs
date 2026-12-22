//! Which tool a command calls, as upstream recorded it.

use serde_json::{Value, json};
use talia_acp::model::{ToolCall, mcp_identity};

#[test]
fn a_shell_command_that_calls_a_tool_is_read_as_upstream_reads_it() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/identity.json")).unwrap();
    for case in cases {
        let mut call = ToolCall {
            command: case["command"].as_str().map(str::to_owned),
            ..ToolCall::default()
        };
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
