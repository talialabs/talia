//! Output of a tool call that comes piece by piece, as version 2 sends it.

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Plain, Session, open_input, usual};
use talia_provider::AdapterEvent;

/// The rows of the turn's calls as they stood last.
fn rows(events: &[AdapterEvent]) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    for event in events {
        let AdapterEvent::TurnItemUpdated { item, .. } = event else {
            continue;
        };
        let item = serde_json::to_value(item).unwrap();
        if item["type"] == "assistant_message" || item["type"] == "user_message" {
            continue;
        }
        rows.retain(|known| known["id"] != item["id"]);
        rows.push(item);
    }
    rows
}

async fn after(updates: &[Value]) -> Vec<Value> {
    let agent = Agent::new(usual());
    let mut session = Session::open(&agent, Plain::default(), open_input("full-access", None))
        .await
        .unwrap();
    let turn = session.next_turn("go");
    let prompt = session.start(turn).await;
    for update in updates {
        agent.update(0, "native-1", update.clone());
    }
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    rows(
        &session
            .until(|event| matches!(event, AdapterEvent::TurnTerminal { .. }))
            .await,
    )
}

fn piece(call: &str, text: &str) -> Value {
    let content = json!({"type": "content", "content": {"type": "text", "text": text}});
    json!({"sessionUpdate": "tool_call_content_chunk", "toolCallId": call, "content": content})
}

fn call(kind: &str, more: Value) -> Value {
    let mut call = json!({
        "sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Run it",
        "kind": kind, "status": "in_progress",
    });
    let more = more.as_object().unwrap().clone();
    call.as_object_mut().unwrap().extend(more);
    call
}

#[tokio::test]
async fn pieces_of_output_are_put_together() {
    let rows = after(&[
        call("execute", json!({"rawInput": {"command": "make"}})),
        piece("c1", "one "),
        piece("c1", "two"),
    ])
    .await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["type"], "command_execution");
    assert_eq!(rows[0]["output"], "one two", "{rows:?}");
}

#[tokio::test]
async fn pieces_go_after_what_the_call_already_returned() {
    let rows = after(&[
        call("execute", json!({"rawOutput": {"output": "first;"}})),
        piece("c1", "second"),
    ])
    .await;
    assert_eq!(rows[0]["output"], "first;second", "{rows:?}");
}

#[tokio::test]
async fn a_piece_of_a_call_that_was_never_told_of_has_a_row_of_its_own() {
    let rows = after(&[piece("c9", "hello")]).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let text = rows[0].to_string();
    assert!(text.contains("hello"), "{text}");
}

#[tokio::test]
async fn a_piece_that_is_a_diff_names_its_file() {
    let diff = json!({"type": "diff", "path": "/work/a.txt", "newText": "new"});
    let rows = after(&[
        call("edit", json!({})),
        json!({"sessionUpdate": "tool_call_content_chunk", "toolCallId": "c1", "content": diff}),
    ])
    .await;
    assert_eq!(rows[0]["type"], "file_change");
    let text = rows[0].to_string();
    assert!(text.contains("new"), "{text}");
}
