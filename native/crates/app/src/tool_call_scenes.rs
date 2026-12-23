//! Calls of the server's own tools in a thread, each said in words, beside one of another
//! server's, said by the title that server gave it.

use serde_json::{Value, json};
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ToolKind};
use talia_native_client::{other_tools, tool_sentences};

use crate::app::App;
use crate::scenes::{answer, item, show, thread_of, tool, user};

/// A call as the thread holds it; `status` is the one on the wire.
fn call(id: &str, name: &str, status: &str, input: Value, output: Value) -> std::sync::Arc<Item> {
    let declined = status == "declined";
    let status = if declined { "cancelled" } else { status };
    let mut made = tool(ToolKind::Other, name, "");
    made.own = tool_sentences::read(name, status, declined, &input, &output);
    made.declined = declined;
    made.args = { input.as_object().into_iter().flatten() }
        .map(|(key, value)| {
            let value = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            (key.clone(), value)
        })
        .collect();
    made.output = output.as_str().unwrap_or_default().to_owned();
    let status = match status {
        "completed" => Status::Done,
        "failed" => Status::Failed,
        "cancelled" => Status::Cancelled,
        _ => Status::Running,
    };
    item(id, "r1", status, Kind::Tool(made))
}

/// With what the server says of a tool of another server.
fn foreign(mut made: std::sync::Arc<Item>) -> std::sync::Arc<Item> {
    let source = json!({"key": "mcp:harbour", "name": "Harbour", "kind": "integration"});
    if let Kind::Tool(tool) = &mut std::sync::Arc::make_mut(&mut made).kind {
        tool.other = other_tools::read(&tool.title, Some("schedule task"), &source);
    }
    made
}

pub(crate) fn calls(app: &mut App, dark: bool) {
    let own = |tool: &str| format!("mcp__t3-code__{tool}");
    let pull = "https://github.com/keeper/lighthouse/pull/12";
    let items = vec![
        user(
            "ask",
            "r1",
            "Check the lamp every morning, and link the fix.",
        ),
        call(
            "schedule",
            &own("schedule_task"),
            "completed",
            json!({"prompt": "say: Lamp checked."}),
            json!("Scheduled for 07:00."),
        ),
        call(
            "link",
            &own("link_pull_request"),
            "completed",
            json!({"url": pull}),
            json!("{\"error\":\"The pull request was not found.\"}"),
        ),
        call(
            "delegate",
            &own("delegate_task"),
            "declined",
            json!({"task": "Read the harbour log."}),
            Value::Null,
        ),
        call(
            "wait",
            &own("t3_thread_wait"),
            "cancelled",
            json!({"threadId": "t2"}),
            Value::Null,
        ),
        call(
            "issue",
            &own("read_issue"),
            "idle",
            json!({"number": 4}),
            Value::Null,
        ),
        foreign(call(
            "foreign",
            "mcp__harbour__schedule_task",
            "completed",
            json!({"prompt": "high water"}),
            json!("Noted."),
        )),
        answer(
            "between",
            "r1",
            "The pull request is not there. Reading it.",
        ),
        call(
            "read",
            &own("pull_request_read"),
            "running",
            json!({"number": 12}),
            Value::Null,
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
    if let Some(main) = app.main_mut() {
        main.toggle("group:schedule");
    }
}
