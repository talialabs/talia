//! `orchestration.searchThread` and `searchThreadStream`.

use anyhow::Result;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest};

use crate::fixture::Server;

const UNARY: &str = "orchestration.searchThread";
const STREAM: &str = "orchestration.searchThreadStream";

fn recorded() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/thread-find.json"
    ))?)
}

async fn frames(server: &Server, request: &Value) -> Result<Vec<Value>, RpcError> {
    let mut frames: Vec<Value> = Vec::new();
    let request = RpcRequest::local(STREAM, request.clone());
    server.app.rpc.stream(request, &mut frames).await?;
    Ok(frames)
}

/// As text: the order of the keys counts too.
fn texts(frames: &[Value]) -> Vec<String> {
    frames.iter().map(talia_json::stringify).collect()
}

#[tokio::test]
async fn find_answers_as_upstream() -> Result<()> {
    let recorded = recorded()?;
    let provider = serde_json::from_value(recorded["provider"].clone())?;
    let server = Server::with_providers(&recorded["tables"], 0, vec![provider]).await?;
    let cases = recorded["cases"].as_array().cloned().unwrap_or_default();
    assert!(!cases.is_empty(), "nothing was recorded");
    let mut different = Vec::new();
    for case in &cases {
        let request = &case["request"];
        if let Some(tag) = case["error"].as_str() {
            let answer = frames(&server, request).await;
            let cause = match &answer {
                Err(RpcError::Fail(error)) => error["cause"]["cause"]["name"].as_str(),
                _ => None,
            };
            if cause != Some(tag) {
                different.push(format!("{request}: {answer:?}, upstream fails with {tag}"));
            }
            continue;
        }
        let theirs = texts(case["frames"].as_array().map_or(&[][..], Vec::as_slice));
        let ours = texts(&frames(&server, request).await?);
        // Upstream answers a query it has already counted in one frame; here
        // the first match is sent again.
        let same = match case["fresh"].as_bool() {
            Some(true) => ours == theirs,
            _ => ours.last() == theirs.last(),
        };
        if !same {
            different.push(format!("{request}:\n  {ours:?}\n  {theirs:?}"));
        }
        let last = server
            .app
            .rpc
            .call(RpcRequest::local(UNARY, request.clone()))
            .await?;
        if Some(&talia_json::stringify(&last)) != theirs.last() {
            different.push(format!("{request}: the unary answer {last}"));
        }
    }
    assert!(
        different.is_empty(),
        "{} of {} differ:\n{}",
        different.len(),
        cases.len(),
        different[..different.len().min(8)].join("\n")
    );
    Ok(())
}

#[tokio::test]
async fn a_changed_thread_is_read_again() -> Result<()> {
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let request = json!({ "threadId": "thread:auth", "query": "pineapple", "skills": [] });
    let before = frames(&server, &request).await?;
    assert_eq!(
        before.last().map(|last| &last["totalMatches"]),
        Some(&json!(0))
    );
    server
        .write(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = json_set(payload_json, '$.text', 'a pineapple')
             WHERE turn_item_id = 'item:1';
             INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
               stream_version, event_type, occurred_at, actor_kind, payload_json,
               metadata_json, application_event_version)
             VALUES ('event:later', 'thread', 'thread:auth', 1000, 'turn-item.updated',
               '2026-09-28T00:00:00.000Z', 'server', '{}', '{}', 2);",
        )
        .await?;
    let after = frames(&server, &request).await?;
    assert_eq!(
        after.last().map(|last| &last["totalMatches"]),
        Some(&json!(1))
    );
    Ok(())
}

/// The steps that no search shows are most of a long thread: they are not
/// read, neither the thread's own nor those of the thread it was forked from.
/// Here reading one would fail.
#[tokio::test]
async fn what_is_not_searched_is_not_read() -> Result<()> {
    let recorded = recorded()?;
    let whole = Server::new(&recorded["tables"], 0).await?;
    let unreadable = Server::new(&recorded["tables"], 0).await?;
    unreadable
        .write(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = '{}' WHERE type = 'reasoning';
             INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
               run_id, ordinal, type, status, updated_at, payload_json)
             SELECT 'item:unread:' || type.value || ':' || message.turn_item_id,
               message.thread_id, message.run_id, message.ordinal, type.value, 'completed',
               message.updated_at, '{}'
             FROM orchestration_v2_projection_turn_items AS message,
               json_each('[\"command_execution\",\"file_change\"]') AS type
             WHERE message.type = 'user_message';",
        )
        .await?;
    for thread in ["thread:auth", "thread:fork"] {
        let request = json!({ "threadId": thread, "query": "auth", "skills": [] });
        let found = frames(&whole, &request).await?;
        assert_ne!(
            found.last().map(|last| &last["totalMatches"]),
            Some(&json!(0))
        );
        assert_eq!(texts(&frames(&unreadable, &request).await?), texts(&found));
    }
    Ok(())
}

/// A stored message that nests without end neither ends the server nor hides
/// what the thread says beside it.
#[tokio::test]
async fn a_thread_with_a_deeply_nested_message_is_searched() -> Result<()> {
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let request = json!({ "threadId": "thread:auth", "query": "auth", "skills": [] });
    let before = frames(&server, &request).await?;
    server
        .write(
            "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
               run_id, ordinal, type, status, updated_at, payload_json)
             SELECT 'item:deep', thread_id, run_id, 1000, type, status, updated_at,
               json_set(payload_json, '$.id', 'item:deep', '$.ordinal', 1000,
                 '$.messageId', 'reply:deep', '$.text',
                 replace(hex(zeroblob(50000)), '0', '> ') || 'buried *words*')
             FROM orchestration_v2_projection_turn_items
             WHERE type = 'assistant_message' AND thread_id = 'thread:auth' LIMIT 1;
             INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
               stream_version, event_type, occurred_at, actor_kind, payload_json,
               metadata_json, application_event_version)
             VALUES ('event:deep', 'thread', 'thread:auth', 1000, 'turn-item.updated',
               '2026-09-28T00:00:00.000Z', 'server', '{}', '{}', 2);",
        )
        .await?;
    let deep = json!({ "threadId": "thread:auth", "query": "buried words", "skills": [] });
    let found = frames(&server, &deep).await?;
    assert_eq!(
        found.last().map(|last| &last["totalMatches"]),
        Some(&json!(1))
    );
    let after = frames(&server, &request).await?;
    let total = |frames: &[Value]| frames.last().map(|last| last["totalMatches"].clone());
    assert_eq!(total(&after), total(&before));
    Ok(())
}
